//! What the native back end of a generator needs to know about a program.
//!
//! A program compiled with `baml pack --native --shared` is a shared library
//! called through the `baml_lib_*` C functions; values cross as bytes in the
//! format of `bex2_boundary/README.md`. A generator whose back end is
//! [`Backend::Native`](crate::Backend::Native) writes, per type, straight-line
//! code that encodes a host value into those bytes and decodes them back.
//! This module decides, once for every language:
//!
//! - which functions the library can run ([`NativePlan::functions`]); the
//!   others get a body that raises "not available on the native back end";
//! - the byte shape of every type those functions reach ([`NTy`]): which
//!   classes, enums and unions need a codec;
//! - a key per type ([`NTy::key`]) that the generated runtime also computes
//!   from the library's `describe`: to check the library against the SDK
//!   when it loads, and to learn how the library lays out each union.
//!
//! Function ids and type ids are positions in `describe`, stable for one
//! build only, so generated code never hard-codes them: it looks names up
//! when the library loads.
//!
//! Unions. The library's own types keep a union's nesting as the program
//! wrote it (`(int | string)? | bool` is `opt(union(bool | union(int |
//! string)))` in `describe`), orders members per site, and that nesting is
//! lost in the generators' types (they are canonical). So the plan flattens
//! every union (members are never unions or optionals; a `null` anywhere
//! makes the union nullable), the keys compare unions as flat sets, and the
//! generated runtime builds each union occurrence's decoder from `describe`
//! when the library loads (reading the library's nesting, then handing each
//! leaf to the generated decoder of the matching member). Host to library,
//! a union is self-described and the library picks the member, so nesting
//! does not matter there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use baml_base::Literal;

use crate::{ClassCrossing, Function, Name, Symbol, SymbolPool, Ty};

/// The byte shape of a type, as the native library reads and writes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NTy {
    Int,
    Float,
    Bool,
    String,
    /// `uint8array`.
    Bytes,
    Bigint,
    /// A bigint literal (its decimal value; always one): the bytes of a
    /// `bigint`. `describe` lists it as a literal with its value (format 4),
    /// and a union keeps each bigint literal as a member of its own. The
    /// host checks the value before sending.
    BigintLit(Vec<String>),
    /// `null`: no bytes.
    Null,
    /// A literal type: no bytes, the type says the value.
    Literal(Literal),
    /// A class crossing by its fields: each field in declaration order.
    /// A generic class carries its (concrete) type arguments: each
    /// instantiation is a codec of its own, its fields substituted; empty
    /// for a class that is not generic.
    Class(Name, Vec<NTy>),
    /// An enum: a `u32` variant index in declaration order.
    Enum(Name),
    /// Variants of an enum as literal types (`E0.A`), sorted and unique:
    /// bytes and layout of the enum, as the library describes them; the host
    /// checks the variant before sending.
    EnumLit(Name, Vec<String>),
    /// `T?`: a presence byte, then `T`. `T` is never an optional; around a
    /// union it is the union's nullability (decoded as `describe` says).
    Optional(Box<NTy>),
    List(Box<NTy>),
    Map(Box<NTy>, Box<NTy>),
    Tuple(Vec<NTy>),
    /// A union, by its index in [`NativePlan::unions`]: flat (since format 3), as
    /// the library lays every union out. Library to host: one member index
    /// into the member list `describe` gives. Host to library: the
    /// self-describing form.
    Union(usize),
    /// The self-describing form: `unknown` (and interfaces when handles are unavailable).
    Any,
    /// A BAML interface crossing as a live Bridge3 handle (`caps.handles`),
    /// preserving its qualified name, generic type arguments, and associated-type bindings.
    Interface(Name, Vec<NTy>, Vec<(String, NTy)>),
    /// An instance of an opaque class (a Rust-backed class: files, sockets,
    /// cancel tokens): a `u64` handle both ways
    /// ([`NativeCaps::handles`]). Self-describing: tag 10, its type id,
    /// then the handle.
    Handle(Name),
    /// A function type, only as a whole parameter or result (the library
    /// accepts and calls nothing else). Host to library: `u8` kind (0 a
    /// handle the library issued under this same type, 1 a host function
    /// id), then a `u64`. Library to host: a `u64` handle.
    Function(Box<NFn>),
    /// `baml.host.Value`: a value the host owns, as tag 17 and the host's
    /// `u64` token, in typed positions too ([`NativeCaps::host_values`]).
    HostValue,
    /// Open type parameter name (for parametric generic classes/functions).
    TypeParam(String),
    /// `reflect.Type` value crossing by description (tag 18).
    TypeVal,
    /// `Future<T>` handle (`throws` carries the failure type).
    Future(Box<NTy>, Box<NThrows>),
}

/// A function type the library can check every value against: no type
/// parameter, function or future in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NFn {
    /// `(name the program gave it, if any, shape)`, in order.
    pub params: Vec<(Option<String>, NTy)>,
    /// Parallel to `params`: true when the corresponding parameter is optional (`?`).
    pub optional: Vec<bool>,
    pub ret: NTy,
    pub throws: NThrows,
}

/// What a function type says it throws.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NThrows {
    /// No `throws` clause: any thrown value, read as `unknown`.
    Undeclared,
    /// `throws never`: nothing may be thrown.
    Never,
    /// A thrown value must be of this type (self-describing on the wire).
    Ty(NTy),
}

/// What a generator's native runtime implements beyond plain values. The
/// plan decides from it what is available and, when not, why; a generator
/// switches a capability on when its runtime handles it, which changes
/// nothing for the other generators.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
// Independent switches, one per thing a runtime may implement.
#[allow(clippy::struct_excessive_bools)]
pub struct NativeCaps {
    /// `timeout_ms` goes to the library (`baml_lib_call`), not a host timer.
    pub deadlines: bool,
    /// Methods of the project's classes (`Class.method`, `self` first).
    pub methods: bool,
    /// Values that cross as handles: opaque class instances.
    pub handles: bool,
    /// Function values the library returns (called with target kind 1),
    /// and passed back where the same function type is declared.
    pub function_values: bool,
    /// Host functions: a host callable passed for a function-typed
    /// parameter.
    pub host_functions: bool,
    /// Host values (`baml.host.Value`, tag 17) and host errors (a reply
    /// the library turns into `baml.errors.HostCallable`); `HostCallable` is
    /// then a class with fields (its `_handle` is a host value).
    pub host_values: bool,
    /// The host sends unions whose members the library cannot tell apart
    /// by shape alone (two lists, two maps, two tuples of one length). It
    /// either names the member (tag 16, one index into the flat member list
    /// of that site: member orders follow the source, so they differ by
    /// site), or sends the self-describing form where its tag already says
    /// what today's SDK of its language picks (Python: a list is a list, a
    /// tuple a tuple); the library then picks by today's rule and refuses
    /// what today refuses (`[]` under `int[] | string[]`). Without it such
    /// a function is not available.
    pub union_member_index: bool,
}

impl NativeCaps {
    /// Plain values only.
    pub const NONE: Self = Self {
        deadlines: false,
        methods: false,
        handles: false,
        function_values: false,
        host_functions: false,
        host_values: false,
        union_member_index: false,
    };
    /// Everything the library has.
    pub const ALL: Self = Self {
        deadlines: true,
        methods: true,
        handles: true,
        function_values: true,
        host_functions: true,
        host_values: true,
        union_member_index: true,
    };
}

/// What a function is to the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FnKind {
    Free,
    /// A static method of this class.
    Static(Name),
    /// An instance method of this class: its first parameter is `self`.
    Instance(Name),
}

/// A method of an interface implementation, as the plan files it: the
/// library's export name and the plan's key.
#[derive(Clone, Copy)]
struct Export<'a> {
    describe: &'a str,
    fqn: &'a str,
}

/// One union: its members, flattened (never a union, an optional or
/// `null`), in source order, and each member's number on the wire.
#[derive(Clone, Debug)]
pub struct NUnion {
    pub members: Vec<NTy>,
    /// `numbers[i]` is the wire number of `members[i]`: its place in the
    /// library's canonical order (rule 9, `UnionNamer`), which depends only
    /// on the member types. A value that fits several members is matched in
    /// `members`' order (the order written).
    pub numbers: Vec<u32>,
    /// The union is `baml.json.json` (the library's flat form of it): a
    /// host value written through it must be json (json kinds only, string
    /// keys, no NaN or infinity), as today's back end checks.
    pub json: bool,
}

impl NUnion {
    /// Members sorted by canonical Rule 9 wire index (`(wire_number, &NTy)`),
    /// matching `bex2_boundary`'s union member numbering directly without any
    /// per-site load-time remapping table.
    pub fn members_by_wire_order(&self) -> Vec<(u32, &NTy)> {
        let mut pairs: Vec<(u32, &NTy)> = self
            .numbers
            .iter()
            .copied()
            .zip(self.members.iter())
            .collect();
        pairs.sort_by_key(|(num, _)| *num);
        pairs
    }
}

/// One class the generated code encodes or decodes.
#[derive(Clone, Debug)]
pub struct NClass {
    pub name: Name,
    /// The type arguments of this instantiation of a generic class (empty
    /// for a class that is not generic). The library describes the generic
    /// class once (its fields over its parameters) and sends an instance's
    /// fields with the arguments substituted.
    pub args: Vec<NTy>,
    /// The generic class's parameter names, in order (empty when `args` is).
    pub params: Vec<String>,
    /// `(BAML field name, shape)` in declaration order, arguments
    /// substituted.
    pub fields: Vec<(String, NTy)>,
}

/// One enum the generated code encodes or decodes.
#[derive(Clone, Debug)]
pub struct NEnum {
    pub name: Name,
    /// Variant names in declaration order.
    pub variants: Vec<String>,
}

/// A function the library can run.
#[derive(Clone, Debug)]
pub struct NFunction {
    /// `(BAML parameter name, shape)`, in order.
    pub params: Vec<(String, NTy)>,
    /// Per parameter: whether it has a default (an omitted argument is
    /// then fine).
    pub defaults: Vec<bool>,
    pub ret: NTy,
    pub kind: FnKind,
    /// The key a runtime finds it by in `describe`: a free function by its
    /// name (`raises_test.Parse`), a method by its class's qualified name and
    /// its own name (`methods_on_classes.Greeter.create`). Runtimes match a
    /// method through `method_of` (the class's type id) and the method's
    /// name, never by how `describe` spells the class in the method's name.
    pub describe_name: String,
}

/// Everything the native back end needs, computed once from the pool.
#[derive(Clone, Debug, Default)]
pub struct NativePlan {
    /// Every free function and method of the pool, by its FQN
    /// (`Name::to_string()`, plus `.<method>` for methods): the shapes when
    /// the library can run it, else the reason it cannot.
    pub functions: BTreeMap<String, Result<NFunction, String>>,
    /// Classes reached from a supported function, in a fixed order.
    pub classes: Vec<NClass>,
    pub enums: Vec<NEnum>,
    /// Unions a host value is written as (self-describing, so one encoder
    /// per member list is enough).
    pub unions: Vec<NUnion>,
    /// Opaque classes reached from a supported function (their values are
    /// handles), in a fixed order.
    pub handles: Vec<Name>,
    /// What the generator's runtime implements.
    pub caps: NativeCaps,
    /// Functions whose only obstacle is a type parameter (their own, or
    /// their class's for a method of a generic class), by FQN: the
    /// `describe` name a runtime finds them by. The library runs them
    /// after `baml_lib_instantiate` with the call's type arguments; a
    /// runtime binds its codecs to the derived function's description.
    pub generic: BTreeMap<String, String>,
}

/// The name `describe` gives a function or type of the program: the
/// program's own items without their package (`raises_test.ParseError`),
/// other packages' items with it (`baml.panics.UserPanic`).
pub fn describe_name(name: &Name) -> String {
    name.render_dotted(true)
}

/// Why another package's function has no typed codec (a runtime binds it
/// from `describe` when the library exports it).
const OTHER_PACKAGE: &str = "the native library exports the project's own functions only";

/// Why a generic function cannot run yet.
const GENERIC: &str = "the library leaves out functions that reach a type parameter or a generic class until it passes type arguments";

impl NativePlan {
    /// Builds the plan for every function of `pool`, for a runtime with
    /// the capabilities `caps`.
    pub fn build(pool: &SymbolPool, caps: NativeCaps) -> Self {
        Self::build_with_exports(pool, caps, &[])
    }

    /// [`Self::build`], with the methods of interface implementations
    /// (`exported`, from [`crate::exported_methods`]): each under its view
    /// key ([`crate::ExportedMethod::fqn`]), and a plain one also under the
    /// class's own method key (`<class>.<method>`), `pool` having it among
    /// the class's methods ([`crate::with_plain_methods`]). Both call the
    /// library's `<Class as Interface>.method`, also for a class of another
    /// package (the library exports every implementation in the program).
    pub fn build_with_exports(
        pool: &SymbolPool,
        caps: NativeCaps,
        exported: &[crate::ExportedMethod],
    ) -> Self {
        let plain: HashMap<String, &crate::ExportedMethod> = exported
            .iter()
            .filter(|e| e.access == crate::MethodAccess::Plain)
            .map(|e| (format!("{}.{}", e.class, e.function.name), e))
            .collect();
        let mut b = Builder {
            pool,
            plan: NativePlan {
                caps,
                ..NativePlan::default()
            },
            class_state: HashMap::new(),
            enum_index: HashMap::new(),
            union_index: HashMap::new(),
            alias_stack: Vec::new(),
        };
        let mut entries: Vec<(&Name, &Symbol)> = pool.iter().collect();
        entries.sort_by_key(|(name, _)| *name);
        for (name, symbol) in entries {
            match symbol {
                Symbol::Function(f) => {
                    let result = b.function(name, f, &FnKind::Free, None);
                    b.plan.functions.insert(name.to_string(), result);
                }
                Symbol::Class(c) => {
                    let kinds = c
                        .static_methods
                        .iter()
                        .map(|m| (m, FnKind::Static(name.clone())))
                        .chain(
                            c.instance_methods
                                .iter()
                                .map(|m| (m, FnKind::Instance(name.clone()))),
                        );
                    for (m, kind) in kinds {
                        let fqn = format!("{name}.{}", m.name);
                        let export = plain.get(&fqn).map(|e| Export {
                            describe: &e.describe_name,
                            fqn: &fqn,
                        });
                        let result = b.function(name, m, &kind, export);
                        b.plan.functions.insert(fqn, result);
                    }
                }
                _ => {}
            }
        }
        for e in exported {
            let kind = if e.is_instance {
                FnKind::Instance(e.class.clone())
            } else {
                FnKind::Static(e.class.clone())
            };
            let export = Export {
                describe: &e.describe_name,
                fqn: &e.fqn,
            };
            let f = e.function.projections_unknown();
            let result = b.function(&e.class, &f, &kind, Some(export));
            b.plan.functions.insert(e.fqn.clone(), result);
        }
        b.plan
    }

    /// The function `fqn` (as keyed in [`Self::functions`]) when the library
    /// can run it.
    pub fn function(&self, fqn: &str) -> Result<&NFunction, String> {
        match self.functions.get(fqn) {
            Some(Ok(f)) => Ok(f),
            Some(Err(reason)) => Err(reason.clone()),
            None => Err("not a function of this program".to_string()),
        }
    }

    /// The codec of class `name` with type arguments `args` (empty when
    /// it is not generic).
    pub fn class(&self, name: &Name, args: &[NTy]) -> Option<&NClass> {
        self.classes
            .iter()
            .find(|c| &c.name == name && c.args == args)
    }

    /// The index in [`Self::classes`] of class `name` with arguments `args`.
    pub fn class_index(&self, name: &Name, args: &[NTy]) -> Option<usize> {
        self.classes
            .iter()
            .position(|c| &c.name == name && c.args == args)
    }

    /// The reasons functions were left out, for skip warnings: `(fqn,
    /// reason)`.
    pub fn unsupported(&self) -> impl Iterator<Item = (&str, &str)> {
        self.functions
            .iter()
            .filter_map(|(fqn, r)| r.as_ref().err().map(|e| (fqn.as_str(), e.as_str())))
    }

    /// [`Self::unsupported`] without what a runtime binds when it is called:
    /// a generic function (through `baml_lib_instantiate`, with the call's
    /// type arguments) and another package's function (from `describe`,
    /// when the library exports it). The generator's skip report.
    pub fn skipped(&self) -> impl Iterator<Item = (&str, &str)> {
        self.unsupported().filter(|(fqn, why)| {
            !self.generic.contains_key(*fqn) && !why.starts_with(OTHER_PACKAGE)
        })
    }

    /// The classes and enums (by `describe` name) a type reaches, through
    /// class fields.
    fn reach(&self, t: &NTy, out: &mut BTreeSet<String>) {
        self.reach_from(t, out, &mut HashSet::new());
    }

    /// [`Self::reach`], visiting each class codec (a class with its type
    /// arguments) once: an instance can reach itself through its fields.
    fn reach_from(
        &self,
        t: &NTy,
        out: &mut BTreeSet<String>,
        seen: &mut HashSet<(Name, Vec<NTy>)>,
    ) {
        match t {
            NTy::Class(n, args) => {
                for a in args {
                    self.reach_from(a, out, seen);
                }
                out.insert(describe_name(n));
                if seen.insert((n.clone(), args.clone()))
                    && let Some(c) = self.class(n, args)
                {
                    for (_, f) in &c.fields {
                        self.reach_from(f, out, seen);
                    }
                }
            }
            NTy::Enum(n) | NTy::EnumLit(n, _) => {
                out.insert(describe_name(n));
            }
            NTy::Optional(t) | NTy::List(t) => self.reach_from(t, out, seen),
            NTy::Map(k, v) => {
                self.reach_from(k, out, seen);
                self.reach_from(v, out, seen);
            }
            NTy::Tuple(items) => items.iter().for_each(|t| self.reach_from(t, out, seen)),
            NTy::Union(i) => self.unions[*i]
                .members
                .iter()
                .for_each(|t| self.reach_from(t, out, seen)),
            NTy::Handle(n) => {
                out.insert(describe_name(n));
            }
            NTy::Interface(_, args, assoc) => {
                for a in args {
                    self.reach_from(a, out, seen);
                }
                for (_, a) in assoc {
                    self.reach_from(a, out, seen);
                }
            }
            NTy::Function(f) => {
                for (_, t) in &f.params {
                    self.reach_from(t, out, seen);
                }
                self.reach_from(&f.ret, out, seen);
                if let NThrows::Ty(t) = &f.throws {
                    self.reach_from(t, out, seen);
                }
            }
            NTy::Future(ok, throws) => {
                self.reach_from(ok, out, seen);
                if let NThrows::Ty(t) = throws.as_ref() {
                    self.reach_from(t, out, seen);
                }
            }
            _ => {}
        }
    }

    /// What the generated runtime checks against `describe` when the library
    /// loads, as JSON: `{"classes": [[name, [field keys]]], "functions":
    /// [[name, [param names], [param keys], result key, [classes and enums
    /// it reaches]]]}`. A class whose fields differ disables the functions
    /// that reach it; a function whose signature differs is disabled; the
    /// rest of the library stays usable.
    pub fn shapes_json(&self, function_describe_name: impl Fn(&str) -> Option<String>) -> String {
        // A generic class is checked by its field names when it binds (its
        // `describe` fields are over its parameters, which no instance's
        // keys show).
        let classes: Vec<serde_json::Value> = self
            .classes
            .iter()
            .filter(|c| c.args.is_empty())
            .map(|c| {
                serde_json::json!([
                    describe_name(&c.name),
                    c.fields
                        .iter()
                        .map(|(_, t)| t.key(self))
                        .collect::<Vec<_>>()
                ])
            })
            .collect();
        let functions: Vec<serde_json::Value> = self
            .functions
            .iter()
            .filter_map(|(fqn, f)| {
                let f = f.as_ref().ok()?;
                let mut reach = BTreeSet::new();
                for (_, t) in &f.params {
                    self.reach(t, &mut reach);
                }
                self.reach(&f.ret, &mut reach);
                Some(serde_json::json!([
                    function_describe_name(fqn)?,
                    f.params.iter().map(|(n, _)| n).collect::<Vec<_>>(),
                    f.params
                        .iter()
                        .map(|(_, t)| t.key(self))
                        .collect::<Vec<_>>(),
                    f.ret.key(self),
                    reach
                ]))
            })
            .collect();
        serde_json::json!({ "classes": classes, "functions": functions }).to_string()
    }
}

impl NTy {
    /// The structural key of this shape, which the generated runtime also
    /// computes from a `describe` type: full depth (classes appear by name
    /// and are checked on their own; the library leaves out recursive
    /// aliases, so keys are finite), literals with their values, a union as
    /// the sorted set of its flattened members, wrapped in `opt(...)` when
    /// it admits `null`.
    /// How an error message names this union member: its key, except that
    /// bigint literals show their values (`1n | 2n`), which the key cannot.
    pub fn label(&self, plan: &NativePlan) -> String {
        match self {
            NTy::BigintLit(vals) => vals
                .iter()
                .map(|v| format!("{v}n"))
                .collect::<Vec<_>>()
                .join(" | "),
            NTy::EnumLit(n, vals) => vals
                .iter()
                .map(|v| format!("{}.{v}", n.name()))
                .collect::<Vec<_>>()
                .join(" | "),
            t => t.key(plan),
        }
    }

    pub fn key(&self, plan: &NativePlan) -> String {
        match self {
            NTy::Int => "int".into(),
            NTy::Float => "float".into(),
            NTy::Bool => "bool".into(),
            NTy::String => "string".into(),
            NTy::Bytes => "bytes".into(),
            NTy::Bigint => "bigint".into(),
            NTy::BigintLit(vals) => match vals.as_slice() {
                [v] => format!("lit:{v}n"),
                _ => "bigint".into(),
            },
            NTy::Null => "null".into(),
            NTy::Any => "unknown".into(),
            NTy::Interface(n, args, assoc) => {
                if args.is_empty() && assoc.is_empty() {
                    format!("interface:{}", describe_name(n))
                } else {
                    let mut parts: Vec<String> = args.iter().map(|a| a.key(plan)).collect();
                    let mut sorted_assoc: Vec<(&str, &NTy)> =
                        assoc.iter().map(|(k, v)| (k.as_str(), v)).collect();
                    sorted_assoc.sort_by_key(|(k, _)| *k);
                    for (k, v) in sorted_assoc {
                        parts.push(format!("{k}={}", v.key(plan)));
                    }
                    format!("interface:{}<{}>", describe_name(n), parts.join(","))
                }
            }
            NTy::Literal(lit) => literal_key(lit),
            // `describe` names an instance by its class (the arguments are
            // an extra key the runtimes do not read).
            NTy::Class(n, _) => format!("class:{}", describe_name(n)),
            NTy::Enum(n) | NTy::EnumLit(n, _) => format!("enum:{}", describe_name(n)),
            NTy::Optional(t) => format!("opt({})", t.key(plan)),
            NTy::List(t) => format!("list({})", t.key(plan)),
            NTy::Map(k, v) => format!("map({},{})", k.key(plan), v.key(plan)),
            NTy::Tuple(items) => format!(
                "tuple({})",
                items
                    .iter()
                    .map(|t| t.key(plan))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            NTy::Union(i) => {
                let mut members: Vec<String> = plan.unions[*i]
                    .members
                    .iter()
                    .map(|t| t.key(plan))
                    .collect();
                members.sort();
                members.dedup();
                format!("union({})", members.join("|"))
            }
            NTy::Handle(n) => format!("class:{}", describe_name(n)),
            NTy::HostValue => "host_value".into(),
            // `describe` writes a whole parameter's or result's function
            // type in full: parameter types (no names), result, throws.
            NTy::Function(f) => format!(
                "fn({})->{}!{}",
                f.params
                    .iter()
                    .map(|(_, t)| t.key(plan))
                    .collect::<Vec<_>>()
                    .join(","),
                f.ret.key(plan),
                match &f.throws {
                    NThrows::Undeclared => "unknown".to_string(),
                    NThrows::Never => "null".to_string(),
                    NThrows::Ty(t) => t.key(plan),
                }
            ),
            NTy::TypeParam(name) => format!("tp:{name}"),
            NTy::TypeVal => "type".into(),
            NTy::Future(ok, throws) => format!(
                "future({})!{}",
                ok.key(plan),
                match throws.as_ref() {
                    NThrows::Undeclared => "unknown".to_string(),
                    NThrows::Never => "null".to_string(),
                    NThrows::Ty(t) => t.key(plan),
                }
            ),
        }
    }

    /// Returns `true` if this shape mentions any open [`NTy::TypeParam`].
    pub fn has_type_param(&self) -> bool {
        match self {
            NTy::TypeParam(_) => true,
            NTy::Class(_, args) => args.iter().any(Self::has_type_param),
            NTy::Interface(_, args, assoc) => {
                args.iter().any(Self::has_type_param)
                    || assoc.iter().any(|(_, t)| t.has_type_param())
            }
            NTy::Optional(t) | NTy::List(t) => t.has_type_param(),
            NTy::Map(k, v) => k.has_type_param() || v.has_type_param(),
            NTy::Tuple(items) => items.iter().any(Self::has_type_param),
            NTy::Function(f) => {
                f.params.iter().any(|(_, t)| t.has_type_param())
                    || f.ret.has_type_param()
                    || matches!(&f.throws, NThrows::Ty(t) if t.has_type_param())
            }
            NTy::Future(ok, throws) => {
                ok.has_type_param()
                    || matches!(throws.as_ref(), NThrows::Ty(t) if t.has_type_param())
            }
            _ => false,
        }
    }

    /// Substitutes open [`NTy::TypeParam`]s using `env`.
    #[must_use]
    pub fn substitute(&self, env: &HashMap<String, NTy>) -> NTy {
        if env.is_empty() {
            return self.clone();
        }
        match self {
            NTy::TypeParam(name) => env.get(name).cloned().unwrap_or_else(|| self.clone()),
            NTy::Class(n, args) => {
                NTy::Class(n.clone(), args.iter().map(|a| a.substitute(env)).collect())
            }
            NTy::Interface(n, args, assoc) => NTy::Interface(
                n.clone(),
                args.iter().map(|a| a.substitute(env)).collect(),
                assoc
                    .iter()
                    .map(|(k, v)| (k.clone(), v.substitute(env)))
                    .collect(),
            ),
            NTy::Optional(t) => NTy::Optional(Box::new(t.substitute(env))),
            NTy::List(t) => NTy::List(Box::new(t.substitute(env))),
            NTy::Map(k, v) => NTy::Map(Box::new(k.substitute(env)), Box::new(v.substitute(env))),
            NTy::Tuple(items) => NTy::Tuple(items.iter().map(|i| i.substitute(env)).collect()),
            NTy::Function(f) => NTy::Function(Box::new(NFn {
                params: f
                    .params
                    .iter()
                    .map(|(n, t)| (n.clone(), t.substitute(env)))
                    .collect(),
                optional: f.optional.clone(),
                ret: f.ret.substitute(env),
                throws: match &f.throws {
                    NThrows::Undeclared => NThrows::Undeclared,
                    NThrows::Never => NThrows::Never,
                    NThrows::Ty(t) => NThrows::Ty(t.substitute(env)),
                },
            })),
            NTy::Future(ok, throws) => NTy::Future(
                Box::new(ok.substitute(env)),
                Box::new(match throws.as_ref() {
                    NThrows::Undeclared => NThrows::Undeclared,
                    NThrows::Never => NThrows::Never,
                    NThrows::Ty(t) => NThrows::Ty(t.substitute(env)),
                }),
            ),
            other => other.clone(),
        }
    }
}

/// `lit:<JSON>`. A float literal is written as its number: an integral one
/// like an int (`1.0` is `lit:1`: JSON hosts cannot tell them apart), any
/// other in the shortest form that reads back the same.
fn literal_key(lit: &Literal) -> String {
    match lit {
        Literal::Int(i) => format!("lit:{i}"),
        Literal::Bigint(i) => format!("lit:{i}"),
        Literal::Float(s) => match s.parse::<f64>() {
            Ok(f) if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 => {
                #[allow(clippy::cast_possible_truncation)]
                let i = f as i64;
                format!("lit:{i}")
            }
            Ok(f) => format!("lit:{f}"),
            Err(_) => format!("lit:{s}"),
        },
        Literal::Bool(b) => format!("lit:{b}"),
        Literal::String(s) => format!(
            "lit:{}",
            serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
        ),
    }
}

/// Puts decimal bigint values in one order (the generated code only tests
/// membership) and drops repeats.
fn sort_bigint_values(vals: &mut Vec<String>) {
    vals.sort();
    vals.dedup();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Visiting,
    Done,
}

struct Builder<'a> {
    pool: &'a SymbolPool,
    plan: NativePlan,
    /// Class → its outcome; `Visiting` while its fields are being lowered
    /// (a recursive reference is fine: the class is a named codec).
    class_state: HashMap<(Name, Vec<NTy>), Result<State, String>>,
    enum_index: HashMap<Name, usize>,
    union_index: HashMap<(Vec<NTy>, bool), usize>,
    /// The recursive aliases being unrolled: a reference to one of them
    /// inside its own unrolling is `unknown`, as the library describes it.
    alias_stack: Vec<Name>,
}

/// How many members of a union the library cannot tell apart by a value's
/// own kind (lists, maps, tuples of one arity): with two, it refuses every
/// value (the step-1 union rule).
fn ambiguous_members(members: &[NTy]) -> Option<&'static str> {
    let lists = members.iter().filter(|m| matches!(m, NTy::List(_))).count();
    let maps = members.iter().filter(|m| matches!(m, NTy::Map(..))).count();
    let mut arities: Vec<usize> = members
        .iter()
        .filter_map(|m| match m {
            NTy::Tuple(items) => Some(items.len()),
            _ => None,
        })
        .collect();
    let tuples = arities.len();
    arities.sort_unstable();
    arities.dedup();
    if lists > 1 {
        Some("list")
    } else if maps > 1 {
        Some("map")
    } else if arities.len() < tuples {
        Some("tuple")
    } else {
        None
    }
}

impl Builder<'_> {
    fn function(
        &mut self,
        name: &Name,
        f: &Function,
        kind: &FnKind,
        export: Option<Export<'_>>,
    ) -> Result<NFunction, String> {
        let caps = self.plan.caps;
        let method = !matches!(kind, FnKind::Free);
        if method && !caps.methods {
            return Err(
                "methods are not exported by the native library (free functions only)".into(),
            );
        }
        if !name.is_local() && export.is_none() {
            return Err(format!("{OTHER_PACKAGE}, not package `{}`", name.package()));
        }
        let describe_name = match (kind, &export) {
            (_, Some(export)) => export.describe.to_string(),
            (FnKind::Free, None) => describe_name(name),
            (FnKind::Static(c) | FnKind::Instance(c), None) => {
                format!("{}.{}", describe_name(c), f.name)
            }
        };
        let class_generic = match kind {
            FnKind::Free => false,
            FnKind::Static(c) | FnKind::Instance(c) => {
                matches!(self.pool.get(c), Some(Symbol::Class(cl)) if !cl.generic_params.is_empty())
            }
        };
        // Every method of a generic class is generic in the library (its
        // frame has the class's parameters, then the method's own), static
        // ones included: a runtime infers the class's from the arguments or
        // takes them by name, else `unknown`.
        if !f.generic_params.is_empty() || class_generic {
            let fqn = match (kind, &export) {
                (_, Some(export)) => export.fqn.to_string(),
                (FnKind::Free, None) => name.to_string(),
                _ => format!("{name}.{}", f.name),
            };
            self.plan.generic.insert(fqn, describe_name);
            return Err(GENERIC.into());
        }
        // Lower into a scratch copy first, so a function that fails halfway
        // leaves no classes or unions behind for the emitters.
        let snapshot = (
            self.plan.classes.len(),
            self.plan.enums.len(),
            self.plan.unions.len(),
            self.plan.handles.len(),
        );
        let result = (|| {
            let mut params = Vec::new();
            let mut defaults = Vec::new();
            if let FnKind::Instance(class) = kind {
                // The receiver, in its typed form (a handle for an opaque
                // class).
                let t = self
                    .class(class, &[])
                    .map_err(|e| format!("its class (`self`): {e}"))?;
                params.push(("self".to_string(), t));
                defaults.push(false);
            }
            for a in &f.arguments {
                let t = self
                    .lower_whole(&a.ty, true)
                    .map_err(|e| format!("parameter `{}`: {e}", a.name))?;
                // The library refuses every value of a union whose members it
                // cannot tell apart by shape; a host that names the member
                // (tag 16) can still send them.
                let mut seen = HashSet::new();
                if !caps.union_member_index
                    && let Some(kind) = self.ambiguous(&t, &mut seen)
                {
                    return Err(format!(
                        "parameter `{}`: a union with two {kind} members, which the library refuses for every value (it cannot choose a member yet)",
                        a.name
                    ));
                }
                params.push((a.name.to_string(), t));
                defaults.push(a.default.is_some());
            }
            let ret = match &f.return_type {
                Ty::Never => NTy::Null,
                t => self
                    .lower_whole(t, false)
                    .map_err(|e| format!("return type: {e}"))?,
            };
            Ok(NFunction {
                params,
                defaults,
                ret,
                kind: kind.clone(),
                describe_name: describe_name.clone(),
            })
        })();
        if result.is_ok() {
            // Thrown values are self-describing, so a class the library may
            // throw needs a codec when it can have one; one that cannot (a
            // handle) still arrives, as a generic value.
            let thrown: Vec<&Ty> = match &f.throws {
                Some(Ty::Union(members)) => members.iter().collect(),
                Some(t) => vec![t],
                None => vec![],
            };
            for t in thrown {
                let before = (
                    self.plan.classes.len(),
                    self.plan.enums.len(),
                    self.plan.unions.len(),
                    self.plan.handles.len(),
                );
                if self.lower(t).is_err() {
                    self.rollback(before);
                }
            }
        } else {
            self.rollback(snapshot);
        }
        result
    }

    /// A whole parameter (`param`) or result: where a function type may
    /// stand (the library takes and calls function values nowhere else).
    fn lower_whole(&mut self, ty: &Ty, param: bool) -> Result<NTy, String> {
        let caps = self.plan.caps;
        let mut t = ty;
        let mut hops = 0;
        while let Ty::TypeAlias(name) = t
            && hops < 64
        {
            match self.pool.get(name) {
                Some(Symbol::TypeAlias(a)) if !a.recursive => t = &a.resolves_to,
                _ => break,
            }
            hops += 1;
        }
        let Ty::Function {
            params,
            ret,
            throws,
        } = t
        else {
            return self.lower(ty);
        };
        // A parameter takes a host callable (a host function) or a function
        // value the library returned; a result is a function value.
        let usable = if param {
            caps.host_functions || caps.function_values
        } else {
            caps.function_values
        };
        if !usable {
            return Err("function values need handles, not supported natively yet".into());
        }
        self.function_type(params, ret, throws)
    }

    /// A function type, whole or inside another value: the library issues
    /// a function value under its position's declared type and takes one
    /// back there, so both cross the same way.
    fn function_type(
        &mut self,
        params: &[crate::CallableParam],
        ret: &Ty,
        throws: &Ty,
    ) -> Result<NTy, String> {
        let why = |e: String| {
            format!(
                "its function type must be exact for the library to check every value (no type parameter or future in it): {e}"
            )
        };
        let mut ps = Vec::new();
        let mut optional = Vec::new();
        for p in params {
            optional.push(p.mode == crate::CodegenFunctionParamMode::Optional);
            ps.push((
                p.name.as_ref().map(ToString::to_string),
                self.lower(&p.ty).map_err(why)?,
            ));
        }
        let ret = match ret {
            Ty::Never => NTy::Null,
            t => self.lower(t).map_err(why)?,
        };
        let throws = match throws {
            Ty::TypeVar(p) if crate::is_synthetic_effect_param(p.name()) => NThrows::Undeclared,
            Ty::Never => NThrows::Never,
            t => NThrows::Ty(self.lower(t).map_err(why)?),
        };
        if !self.plan.caps.handles {
            let has_generic_class = ps.iter().any(|(_, t)| self.contains_generic_class(t))
                || self.contains_generic_class(&ret)
                || matches!(&throws, NThrows::Ty(t) if self.contains_generic_class(t));
            if has_generic_class {
                return Err(
                    "a function type containing a generic class instance (it would cross self-described without its type arguments), not available natively yet"
                        .into(),
                );
            }
        }
        Ok(NTy::Function(Box::new(NFn {
            params: ps,
            optional,
            ret,
            throws,
        })))
    }

    fn contains_generic_class(&self, t: &NTy) -> bool {
        match t {
            NTy::Class(_, args) => !args.is_empty(),
            NTy::Optional(inner) | NTy::List(inner) => self.contains_generic_class(inner),
            NTy::Map(k, v) => self.contains_generic_class(k) || self.contains_generic_class(v),
            NTy::Tuple(items) => items.iter().any(|i| self.contains_generic_class(i)),
            NTy::Union(u) => self.plan.unions[*u]
                .members
                .iter()
                .any(|m| self.contains_generic_class(m)),
            NTy::Function(f) => {
                f.params.iter().any(|(_, p)| self.contains_generic_class(p))
                    || self.contains_generic_class(&f.ret)
                    || matches!(&f.throws, NThrows::Ty(t) if self.contains_generic_class(t))
            }
            NTy::Future(ok, throws) => {
                self.contains_generic_class(ok)
                    || matches!(throws.as_ref(), NThrows::Ty(t) if self.contains_generic_class(t))
            }
            _ => false,
        }
    }

    fn nty_contains(&self, haystack: &NTy, needle: &NTy) -> bool {
        if haystack == needle {
            return true;
        }
        match haystack {
            NTy::Optional(inner) | NTy::List(inner) => self.nty_contains(inner, needle),
            NTy::Map(k, v) => self.nty_contains(k, needle) || self.nty_contains(v, needle),
            NTy::Tuple(items) | NTy::Class(_, items) => {
                items.iter().any(|i| self.nty_contains(i, needle))
            }
            NTy::Interface(_, args, assoc) => {
                args.iter().any(|i| self.nty_contains(i, needle))
                    || assoc.iter().any(|(_, i)| self.nty_contains(i, needle))
            }
            NTy::Union(u) => self.plan.unions[*u]
                .members
                .iter()
                .any(|m| self.nty_contains(m, needle)),
            NTy::Function(f) => {
                f.params.iter().any(|(_, p)| self.nty_contains(p, needle))
                    || self.nty_contains(&f.ret, needle)
                    || matches!(&f.throws, NThrows::Ty(t) if self.nty_contains(t, needle))
            }
            NTy::Future(ok, throws) => {
                self.nty_contains(ok, needle)
                    || matches!(throws.as_ref(), NThrows::Ty(t) if self.nty_contains(t, needle))
            }
            _ => false,
        }
    }

    /// A union a value of `t` is written through (host to library) whose
    /// members the library cannot tell apart.
    fn ambiguous(&self, t: &NTy, seen: &mut HashSet<(Name, Vec<NTy>)>) -> Option<&'static str> {
        match t {
            NTy::Union(i) => {
                let members = &self.plan.unions[*i].members;
                ambiguous_members(members)
                    .or_else(|| members.iter().find_map(|m| self.ambiguous(m, seen)))
            }
            NTy::Optional(t) | NTy::List(t) => self.ambiguous(t, seen),
            NTy::Map(k, v) => self.ambiguous(k, seen).or_else(|| self.ambiguous(v, seen)),
            NTy::Tuple(items) => items.iter().find_map(|t| self.ambiguous(t, seen)),
            NTy::Class(n, args) => {
                if !seen.insert((n.clone(), args.clone())) {
                    return None;
                }
                let c = self.plan.class(n, args)?;
                c.fields.iter().find_map(|(_, t)| self.ambiguous(t, seen))
            }
            _ => None,
        }
    }

    fn rollback(&mut self, (classes, enums, unions, handles): (usize, usize, usize, usize)) {
        for c in self.plan.classes.drain(classes..) {
            self.class_state.remove(&(c.name, c.args));
        }
        for e in self.plan.enums.drain(enums..) {
            self.enum_index.remove(&e.name);
        }
        let dropped: Vec<NUnion> = self.plan.unions.drain(unions..).collect();
        for u in dropped {
            self.union_index.remove(&(u.members, u.json));
        }
        self.plan.handles.truncate(handles);
    }

    /// Adds a lowered union member to `out`, flattening unions and
    /// optionals (`nullable` collects every `null`).
    fn flatten_into(&self, m: NTy, out: &mut Vec<NTy>, nullable: &mut bool) {
        match m {
            NTy::Null => *nullable = true,
            NTy::Optional(inner) => {
                *nullable = true;
                self.flatten_into(*inner, out, nullable);
            }
            NTy::Union(j) => {
                for m in self.plan.unions[j].members.clone() {
                    self.flatten_into(m, out, nullable);
                }
            }
            // Each bigint literal is a member of its own (format 4: the
            // library describes `5n` as a literal type, with the bytes of a
            // bigint), and a plain `bigint` next to it does not absorb it.
            // Variants of one enum merge the same way; the whole enum admits
            // them all.
            NTy::EnumLit(name, vals) => {
                if out.contains(&NTy::Enum(name.clone())) {
                    return;
                }
                if let Some(NTy::EnumLit(_, have)) = out
                    .iter_mut()
                    .find(|m| matches!(m, NTy::EnumLit(n, _) if *n == name))
                {
                    have.extend(vals);
                    sort_bigint_values(have);
                } else {
                    out.push(NTy::EnumLit(name, vals));
                }
            }
            NTy::Enum(name) => {
                if let Some(at) = out
                    .iter()
                    .position(|m| matches!(m, NTy::EnumLit(n, _) if *n == name))
                {
                    out[at] = NTy::Enum(name);
                } else if !out.contains(&NTy::Enum(name.clone())) {
                    out.push(NTy::Enum(name));
                }
            }
            m => {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
        }
    }

    fn lower(&mut self, ty: &Ty) -> Result<NTy, String> {
        Ok(match ty {
            Ty::Int => NTy::Int,
            Ty::Bigint => NTy::Bigint,
            Ty::Float => NTy::Float,
            Ty::String => NTy::String,
            Ty::Bool => NTy::Bool,
            Ty::Null => NTy::Null,
            Ty::Uint8Array => NTy::Bytes,
            // The library carries a bigint literal as a bigint (it has no
            // literal form for it); the host checks the value.
            Ty::Literal(Literal::Bigint(n), _) => NTy::BigintLit(vec![n.to_string()]),
            Ty::Literal(lit, _) => NTy::Literal(lit.clone()),
            Ty::Media(kind) => match kind.concrete() {
                Some(concrete) => {
                    let class_name = match concrete {
                        baml_base::ConcreteMediaKind::Image => "Image",
                        baml_base::ConcreteMediaKind::Audio => "Audio",
                        baml_base::ConcreteMediaKind::Video => "Video",
                        baml_base::ConcreteMediaKind::Pdf => "Pdf",
                    };
                    let name = Name::new(
                        baml_base::Name::new("baml"),
                        vec![baml_base::Name::new("media")],
                        baml_base::Name::new(class_name),
                    );
                    if self.pool.get(&name).is_some() {
                        self.class(&name, &[])?
                    } else {
                        self.media_class(&name)
                    }
                }
                None => NTy::Any,
            },
            Ty::Class(name, args) => self.class(name, args)?,
            Ty::Enum(name) => self.enum_(name)?,
            // One variant as a type: the library carries the enum; the host
            // checks the variant.
            Ty::EnumVariant(name, variant) => {
                self.enum_(name)?;
                NTy::EnumLit(name.clone(), vec![variant.to_string()])
            }
            Ty::Interface(name, generics, associated) => {
                let mut seen = HashSet::new();
                let args = generics.iter().chain(associated.iter().map(|(_, t)| t));
                for t in args {
                    if let Some(why) = self.erased_below(t, &mut seen) {
                        return Err(why);
                    }
                }
                if self.plan.caps.handles {
                    let lowered_generics = generics
                        .iter()
                        .map(|t| self.lower(t))
                        .collect::<Result<Vec<_>, _>>()?;
                    let lowered_assoc = associated
                        .iter()
                        .map(|(k, t)| Ok((k.to_string(), self.lower(t)?)))
                        .collect::<Result<Vec<_>, String>>()?;
                    NTy::Interface(name.clone(), lowered_generics, lowered_assoc)
                } else {
                    NTy::Any
                }
            }
            Ty::Unknown | Ty::AssociatedTypeProjection { .. } => NTy::Any,
            Ty::TypeVar(_) => return Err(GENERIC.into()),
            Ty::List(inner) => NTy::List(Box::new(self.lower(inner)?)),
            Ty::Map { key, value } => {
                NTy::Map(Box::new(self.lower(key)?), Box::new(self.lower(value)?))
            }
            Ty::Tuple(items) => NTy::Tuple(
                items
                    .iter()
                    .map(|t| self.lower(t))
                    .collect::<Result<_, _>>()?,
            ),
            Ty::Union(members) => {
                let mut nullable = false;
                let mut out = Vec::new();
                let mut lowered = Vec::new();
                for m in members {
                    lowered.push(self.lower(m)?);
                }
                // `json` keeps its own union (it is checked as json): `json?`
                // is `json`; next to other members the library would flatten
                // its members into theirs, which a host cannot write as json.
                let non_null: Vec<&NTy> = lowered.iter().filter(|m| **m != NTy::Null).collect();
                if lowered.iter().any(|m| self.is_json(m)) {
                    if let [only] = non_null.as_slice() {
                        return Ok((*only).clone());
                    }
                    return Err("a union with a `json` member and other members (the library flattens `json`'s members into it), not available natively yet".into());
                }
                // Multiple distinct interface/any members (e.g. `A | int | B`)
                // all lower to `NTy::Any`, collapsing wire members that the
                // library keeps distinct. Reject such unions at plan time.
                let namer = crate::UnionNamer::new(self.pool);
                let any_sources: usize = members
                    .iter()
                    .zip(lowered.iter())
                    .filter(|(_, l)| matches!(l, NTy::Any))
                    .map(|(m, _)| namer.canonical(m))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .fold(Vec::new(), |mut acc, c| {
                        if !acc.contains(&c) {
                            acc.push(c);
                        }
                        acc
                    })
                    .len();
                if any_sources > 1 {
                    return Err(
                        "a union with multiple distinct interface/unknown members (they collapse on the wire), not available natively yet"
                            .into(),
                    );
                }
                for m in lowered {
                    self.flatten_into(m, &mut out, &mut nullable);
                }
                // Pre-Format-v7: an instance of a generic class crossed a union
                // self-described without its type arguments. Under Bridge3
                // (`caps.handles`) every generic instance carries its realized_type_id.
                if !self.plan.caps.handles
                    && out.len() > 1
                    && out
                        .iter()
                        .any(|m| matches!(m, NTy::Class(_, a) if !a.is_empty()))
                {
                    return Err("a union with an instance of a generic class as a member (it would cross self-described, without its type arguments), not available natively yet".into());
                }
                let inner = match out.len() {
                    0 => NTy::Null,
                    1 => out.pop().expect("one member"),
                    _ => {
                        let numbers = self.member_numbers(ty, &out);
                        NTy::Union(self.union_of(out, numbers, false))
                    }
                };
                if nullable && inner != NTy::Null {
                    NTy::Optional(Box::new(inner))
                } else {
                    inner
                }
            }
            Ty::TypeAlias(name) => self.alias(name)?,
            Ty::Function {
                params,
                ret,
                throws,
            } => {
                if !(self.plan.caps.function_values || self.plan.caps.host_functions) {
                    return Err("function values need handles, not supported natively yet".into());
                }
                return self.function_type(params, ret, throws);
            }
            Ty::Future(value, throws) => {
                if !self.plan.caps.handles {
                    return Err("futures need handles, not supported natively yet".into());
                }
                let ok = match value.as_ref() {
                    Ty::Never => NTy::Null,
                    t => self.lower(t)?,
                };
                let thr = match throws.as_ref() {
                    Ty::TypeVar(p) if crate::is_synthetic_effect_param(p.name()) => {
                        NThrows::Undeclared
                    }
                    Ty::Never => NThrows::Never,
                    t => NThrows::Ty(self.lower(t)?),
                };
                NTy::Future(Box::new(ok), Box::new(thr))
            }
            Ty::Type => return Err("`type` values need handles, not supported natively yet".into()),
            Ty::Resource | Ty::PromptAst => {
                return Err(
                    "resources and prompts need handles, not supported natively yet".into(),
                );
            }
            Ty::Never => return Err("`never` cannot be passed".into()),
        })
    }

    /// Synthetic 5-field `baml.media.<Kind>` class for minimal pools that do
    /// not include stdlib `baml.media` class declarations.
    fn media_class(&mut self, name: &Name) -> NTy {
        let key = (name.clone(), Vec::new());
        if self.class_state.contains_key(&key) {
            return NTy::Class(name.clone(), Vec::new());
        }
        self.class_state.insert(key, Ok(State::Done));
        self.plan.classes.push(NClass {
            name: name.clone(),
            args: Vec::new(),
            params: Vec::new(),
            fields: vec![
                ("_url".into(), NTy::Optional(Box::new(NTy::String))),
                ("_bytes".into(), NTy::Optional(Box::new(NTy::Bytes))),
                ("_base64".into(), NTy::Optional(Box::new(NTy::String))),
                ("_mime_type".into(), NTy::Optional(Box::new(NTy::String))),
                ("_name".into(), NTy::Optional(Box::new(NTy::String))),
            ],
        });
        NTy::Class(name.clone(), Vec::new())
    }

    fn handle(&mut self, name: &Name) -> NTy {
        if !self.plan.handles.contains(name) {
            self.plan.handles.push(name.clone());
        }
        NTy::Handle(name.clone())
    }

    fn union_of(&mut self, members: Vec<NTy>, numbers: Vec<u32>, json: bool) -> usize {
        if let Some(&i) = self.union_index.get(&(members.clone(), json)) {
            return i;
        }
        let i = self.plan.unions.len();
        self.union_index.insert((members.clone(), json), i);
        self.plan.unions.push(NUnion {
            members,
            numbers,
            json,
        });
        i
    }

    /// The wire numbers of the flat members `members` (in the order
    /// written) of union `ty` (rule 9): each member's place in the
    /// library's canonical order, from the shared `UnionNamer` (its
    /// `describe` of each canonical member, with the recursive aliases
    /// being unrolled on the stack, and the order of [`Describe`]). Where
    /// the plan merges members the namer keeps apart (variants of one enum),
    /// the members keep their written positions: the load-time check then
    /// finds the library's members differ and refuses the function.
    fn member_numbers(&self, ty: &Ty, members: &[NTy]) -> Vec<u32> {
        let namer = crate::UnionNamer::new(self.pool);
        let written = namer.written_order(ty);
        // Mirror `flatten_into` and the library's own folding: multiple
        // variants of the same enum (or a variant alongside the whole enum)
        // merge into one enum entry at the first occurrence's position.
        let mut folded: Vec<Ty> = Vec::with_capacity(written.len());
        for t in written {
            match &t {
                Ty::Enum(name) | Ty::EnumVariant(name, _) => {
                    if let Some(pos) = folded.iter().position(|existing| {
                        matches!(existing, Ty::Enum(n) | Ty::EnumVariant(n, _) if n == name)
                    }) {
                        folded[pos] = Ty::Enum(name.clone());
                    } else {
                        folded.push(t);
                    }
                }
                _ => folded.push(t),
            }
        }
        if folded.len() != members.len() {
            return (0..members.len())
                .map(|k| u32::try_from(k).unwrap_or(u32::MAX))
                .collect();
        }
        let keys: Vec<crate::union_order::Describe> = folded
            .iter()
            .map(|t| namer.describe(&namer.canonical(t), &mut self.alias_stack.clone()))
            .collect();
        let mut order: Vec<usize> = (0..keys.len()).collect();
        order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        let mut numbers = vec![0u32; keys.len()];
        for (number, &index) in order.iter().enumerate() {
            numbers[index] = u32::try_from(number).unwrap_or(u32::MAX);
        }
        numbers
    }

    /// `baml.json.json`, as the library describes it: `optional(union[bool,
    /// int, bigint, float, string, list<unknown>, map<string, unknown>])`
    /// (its inner references are `unknown`, where the library checks the
    /// value against `json` itself).
    fn json(&mut self, name: &Name) -> NTy {
        let members = vec![
            NTy::Bool,
            NTy::Int,
            NTy::Bigint,
            NTy::Float,
            NTy::String,
            NTy::List(Box::new(NTy::Any)),
            NTy::Map(Box::new(NTy::String), Box::new(NTy::Any)),
        ];
        // Numbered as the alias's own body, unrolled once (its inner
        // references `unknown`).
        self.alias_stack.push(name.clone());
        let numbers = self.member_numbers(&Ty::TypeAlias(name.clone()), &members);
        self.alias_stack.pop();
        NTy::Optional(Box::new(NTy::Union(self.union_of(members, numbers, true))))
    }

    fn is_json(&self, t: &NTy) -> bool {
        matches!(t, NTy::Optional(inner) if matches!(**inner, NTy::Union(i) if self.plan.unions[i].json))
    }

    fn enum_(&mut self, name: &Name) -> Result<NTy, String> {
        if self.enum_index.contains_key(name) {
            return Ok(NTy::Enum(name.clone()));
        }
        let Some(Symbol::Enum(e)) = self.pool.get(name) else {
            return Err(format!("enum `{name}` is not in the program"));
        };
        self.enum_index.insert(name.clone(), self.plan.enums.len());
        self.plan.enums.push(NEnum {
            name: name.clone(),
            variants: e.variants.iter().map(|v| v.name.to_string()).collect(),
        });
        Ok(NTy::Enum(name.clone()))
    }

    fn class(&mut self, name: &Name, args: &[Ty]) -> Result<NTy, String> {
        let Some(Symbol::Class(c)) = self.pool.get(name) else {
            return Err(format!("class `{name}` is not in the program"));
        };
        // A generic class: its arguments must be concrete (a type parameter
        // is a generic function's, which waits for the library's type
        // arguments). A union among them is fine: its members' numbers are
        // their places in the canonical order of the union itself, whatever
        // the site. `never` is keyed as `describe` keys it, `null`.
        let mut nargs = Vec::new();
        if !c.generic_params.is_empty() {
            if args.len() != c.generic_params.len() {
                return Err(format!("class `{name}` is generic: {GENERIC}"));
            }
            for a in args {
                let t = match a {
                    Ty::Never => NTy::Null,
                    a => self
                        .lower(a)
                        .map_err(|e| format!("class `{name}` type argument: {e}"))?,
                };
                nargs.push(t);
            }
        }
        let key = (name.clone(), nargs.clone());
        match self.class_state.get(&key) {
            Some(Ok(_)) => return Ok(NTy::Class(name.clone(), nargs)),
            Some(Err(e)) => return Err(e.clone()),
            None => {}
        }
        let refuse = |why: &str| Err(format!("class `{name}` {why}"));
        let handles = self.plan.caps.handles;
        let host_values = self.plan.caps.host_values;
        // Only what cannot be copied is a handle (a Rust-backed class, as the
        // library describes it `opaque`); every other class crosses by its
        // fields, underscore fields included.
        match c.crossing {
            ClassCrossing::HostValue if host_values => return Ok(NTy::HostValue),
            ClassCrossing::Fields | ClassCrossing::Media(_) => {}
            ClassCrossing::Opaque if handles && c.generic_params.is_empty() => {
                return Ok(self.handle(name));
            }
            _ => return refuse("crosses as a handle, not supported natively yet"),
        }
        // Reject non-regular recursive generic instantiations (e.g.
        // `class Chain<T> { next: Chain<Chain<T>>? }`), where a `Visiting`
        // ancestor of the same generic class head has type arguments strictly
        // contained in the new instantiation's arguments. Finite non-expanding
        // transitions (e.g. `C<int>` -> `C<string>`) stay allowed.
        if !nargs.is_empty()
            && self.class_state.iter().any(|((n, anc_args), st)| {
                n == name
                    && matches!(st, Ok(State::Visiting))
                    && anc_args.iter().any(|anc| {
                        nargs
                            .iter()
                            .any(|cur| cur != anc && self.nty_contains(cur, anc))
                    })
            })
        {
            return refuse(
                "has a non-regular recursive generic instantiation, not supported natively",
            );
        }
        self.class_state.insert(key.clone(), Ok(State::Visiting));
        // The library describes a class's fields on their own: an alias
        // being unrolled where the class is reached is unrolled again there.
        let aliases = std::mem::take(&mut self.alias_stack);
        let fields = self.class_fields(name, &key, c, args);
        self.alias_stack = aliases;
        let fields = fields?;
        self.class_state.insert(key, Ok(State::Done));
        self.plan.classes.push(NClass {
            name: name.clone(),
            args: nargs.clone(),
            params: if nargs.is_empty() {
                Vec::new()
            } else {
                c.generic_params.iter().map(ToString::to_string).collect()
            },
            fields,
        });
        Ok(NTy::Class(name.clone(), nargs))
    }

    /// Why the library's pack check leaves out a function whose interface
    /// type argument is `ty`: a type parameter, a generic class, a recursive
    /// alias, a resource or prompt type, reached through type arguments,
    /// containers, unions and the fields of classes that are not opaque.
    fn erased_below(&self, ty: &Ty, seen: &mut HashSet<Name>) -> Option<String> {
        match ty {
            Ty::TypeVar(_) => Some(GENERIC.into()),
            Ty::Resource | Ty::PromptAst => {
                Some("reaches a resource or prompt type, which the library leaves out".into())
            }
            Ty::Class(name, args) => {
                if let Some(why) = args.iter().find_map(|a| self.erased_below(a, seen)) {
                    return Some(why);
                }
                let Some(Symbol::Class(c)) = self.pool.get(name) else {
                    return None;
                };
                if !self.plan.caps.handles && !c.generic_params.is_empty() {
                    return Some(format!("class `{name}` is generic: {GENERIC}"));
                }
                // An opaque class is a handle: nothing below it crosses.
                let opaque = matches!(c.crossing, ClassCrossing::Opaque);
                if opaque || !seen.insert(name.clone()) {
                    return None;
                }
                c.properties
                    .iter()
                    .find_map(|p| self.erased_below(&p.ty, seen))
            }
            Ty::TypeAlias(name) => {
                let Some(Symbol::TypeAlias(a)) = self.pool.get(name) else {
                    return None;
                };
                if !seen.insert(name.clone()) {
                    return None;
                }
                self.erased_below(&a.resolves_to, seen)
            }
            Ty::List(t) => self.erased_below(t, seen),
            Ty::Map { key, value } => self
                .erased_below(key, seen)
                .or_else(|| self.erased_below(value, seen)),
            Ty::Tuple(items) => items.iter().find_map(|t| self.erased_below(t, seen)),
            Ty::Union(members) => members.iter().find_map(|t| self.erased_below(t, seen)),
            Ty::Interface(_, generics, associated) => generics
                .iter()
                .chain(associated.iter().map(|(_, t)| t))
                .find_map(|t| self.erased_below(t, seen)),
            _ => None,
        }
    }

    /// The fields of class `name` (`c`, with arguments `args`), lowered; a
    /// field that cannot be is the class's outcome.
    fn class_fields(
        &mut self,
        name: &Name,
        key: &(Name, Vec<NTy>),
        c: &crate::Class,
        args: &[Ty],
    ) -> Result<Vec<(String, NTy)>, String> {
        let mut fields = Vec::new();
        for p in &c.properties {
            let ty = if c.generic_params.is_empty() {
                p.ty.clone()
            } else {
                subst(&p.ty, &c.generic_params, args)
            };
            // A field over a parameter bound to `never`: `E?` in
            // `Outcome<int, never>` is, as the library reads it, an optional
            // whose value is never present (a presence byte, always 0); a
            // bare `never` elsewhere is keyed `null`, as `describe` keys it.
            let lowered = if is_optional_never(&ty) {
                Ok(NTy::Optional(Box::new(NTy::Null)))
            } else {
                self.lower(&never_as_null(&ty).canonicalize())
            };
            match lowered {
                Ok(t) => fields.push((p.name.to_string(), t)),
                Err(e) => {
                    let e = format!("class `{name}` field `{}`: {e}", p.name);
                    self.class_state.insert(key.clone(), Err(e.clone()));
                    return Err(e);
                }
            }
        }
        Ok(fields)
    }

    fn alias(&mut self, name: &Name) -> Result<NTy, String> {
        if is_json_alias(name) {
            return Ok(self.json(name));
        }
        let Some(Symbol::TypeAlias(a)) = self.pool.get(name) else {
            return Err(format!("alias `{name}` is not in the program"));
        };
        let target = a.resolves_to.clone();
        if !a.recursive {
            return self.lower(&target);
        }
        // A recursive alias, as the library describes it (and as `json`
        // is): unrolled once, `unknown` where an alias being unrolled is
        // reached again. The value there crosses self-described and the
        // library checks it against the alias on arrival.
        if self.alias_stack.contains(name) {
            return Ok(NTy::Any);
        }
        self.alias_stack.push(name.clone());
        let lowered = self.lower(&target);
        self.alias_stack.pop();
        lowered
    }
}

/// Whether `name` is the builtin `baml.json.json` (package `baml`,
/// namespace `json`, name `json`; never a user alias spelled the same).
fn is_json_alias(name: &Name) -> bool {
    !name.is_local()
        && name.package().as_str() == "baml"
        && name.namespace().len() == 1
        && name.namespace()[0].as_str() == "json"
        && name.name().as_str() == "json"
}

/// `ty` with the class's type parameters (`params`, by name) replaced by
/// `args`.
/// `never | null` (an optional of `never`), however it is nested.
fn is_optional_never(ty: &Ty) -> bool {
    fn members(ty: &Ty, out: &mut Vec<Ty>) {
        match ty {
            Ty::Union(ms) => ms.iter().for_each(|m| members(m, out)),
            other => out.push(other.clone()),
        }
    }
    let mut ms = Vec::new();
    members(ty, &mut ms);
    ms.iter().any(|m| matches!(m, Ty::Never))
        && ms.iter().any(|m| matches!(m, Ty::Null))
        && ms.iter().all(|m| matches!(m, Ty::Never | Ty::Null))
}

/// `ty` with `never` as `null` outside function types (a function's
/// `throws never` keeps its meaning).
fn never_as_null(ty: &Ty) -> Ty {
    match ty {
        Ty::Never => Ty::Null,
        Ty::Function { .. } => ty.clone(),
        other => other.map_children(&mut never_as_null),
    }
}

fn subst(ty: &Ty, params: &[baml_base::Name], args: &[Ty]) -> Ty {
    match ty {
        Ty::TypeVar(p) => params
            .iter()
            .position(|n| n == p.name())
            .and_then(|i| args.get(i))
            .cloned()
            .unwrap_or_else(|| ty.clone()),
        // Every node, the type arguments and associated types of an
        // interface (`Iterator<Item = T>`) and function types included.
        other => other.map_children(&mut |t| subst(t, params, args)),
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;

    use super::*;
    use crate::{Freshness, FunctionArgument, Origin, TypeAlias};

    fn name(n: &str) -> Name {
        Name::new(BaseName::new("user"), vec![], BaseName::new(n))
    }

    fn func(args: Vec<Ty>, ret: Ty) -> Symbol {
        Symbol::Function(Function {
            explicit_name: None,
            name: BaseName::new("f"),
            generic_params: vec![],
            docstring: None,
            arguments: args
                .into_iter()
                .enumerate()
                .map(|(i, ty)| FunctionArgument {
                    name: BaseName::new(format!("a{i}")),
                    docstring: None,
                    ty,
                    default: None,
                })
                .collect(),
            return_type: ret,
            throws: None,
            watchers: vec![],
            origin: Origin {
                source_file_path: "m.baml".into(),
                span_start: 0,
            },
        })
    }

    fn plan_of(f: Symbol, extra: Vec<(Name, Symbol)>) -> NativePlan {
        plan_with(f, extra, NativeCaps::NONE)
    }

    fn plan_with(f: Symbol, extra: Vec<(Name, Symbol)>, caps: NativeCaps) -> NativePlan {
        let mut pool = SymbolPool::new();
        pool.insert(name("f"), f);
        pool.extend(extra);
        NativePlan::build(&pool, caps)
    }

    fn fn_ty(params: Vec<Ty>, ret: Ty, throws: Ty) -> Ty {
        Ty::Function {
            params: params
                .into_iter()
                .map(|t| crate::CallableParam::required(None, t))
                .collect(),
            ret: Box::new(ret),
            throws: Box::new(throws),
        }
    }

    #[test]
    fn capabilities_decide_what_is_available() {
        let effect = Ty::TypeVar(crate::ParamTy::new(0, "__effect_param_0".into()));
        let callback = fn_ty(vec![Ty::Int], Ty::String, effect);
        // Without capabilities a callback is unavailable, with the reason
        // the TypeScript SDK gives today.
        let err = plan_of(func(vec![callback.clone()], Ty::Int), vec![])
            .function("user.f")
            .unwrap_err();
        assert!(err.contains("function values need handles"), "{err}");
        // With host functions it is a whole-parameter function type whose
        // undeclared throws is `unknown`, as `describe` writes it.
        let plan = plan_with(func(vec![callback], Ty::Int), vec![], NativeCaps::ALL);
        let f = plan.function("user.f").unwrap();
        assert_eq!(f.params[0].1.key(&plan), "fn(int)->string!unknown");
        // A function type inside another value crosses as a whole one does
        // (the library issues it under its position's type).
        let nested = Ty::List(Box::new(fn_ty(vec![], Ty::Int, Ty::Never)));
        let plan = plan_with(func(vec![nested], Ty::Int), vec![], NativeCaps::ALL);
        let f = plan.function("user.f").unwrap();
        assert_eq!(f.params[0].1.key(&plan), "list(fn()->int!null)");
        // A concrete nested function type is exact and accepted when capabilities allow it.
        let curried = Ty::List(Box::new(fn_ty(
            vec![fn_ty(vec![], Ty::Int, Ty::Never)],
            Ty::Int,
            Ty::Never,
        )));
        let plan = plan_with(func(vec![curried], Ty::Int), vec![], NativeCaps::ALL);
        assert_eq!(
            plan.function("user.f").unwrap().params[0].1.key(&plan),
            "list(fn(fn()->int!null)->int!null)"
        );
        // A future requires `handles` capability; with `NativeCaps::ALL` it lowers to `NTy::Future`.
        let with_future = Ty::List(Box::new(fn_ty(
            vec![Ty::Future(Box::new(Ty::Int), Box::new(Ty::Never))],
            Ty::Int,
            Ty::Never,
        )));
        let plan = plan_with(func(vec![with_future], Ty::Int), vec![], NativeCaps::ALL);
        assert_eq!(
            plan.function("user.f").unwrap().params[0].1.key(&plan),
            "list(fn(future(int)!null)->int!null)"
        );
        let err = plan_with(
            func(
                vec![Ty::Future(Box::new(Ty::Int), Box::new(Ty::Never))],
                Ty::Int,
            ),
            vec![],
            NativeCaps::NONE,
        )
        .function("user.f")
        .unwrap_err();
        assert!(err.contains("futures need handles"), "{err}");
        // A result function type needs function values.
        let ret = fn_ty(vec![Ty::Int], Ty::Int, Ty::Never);
        let caps = NativeCaps {
            host_functions: true,
            ..NativeCaps::NONE
        };
        assert!(
            plan_with(func(vec![], ret.clone()), vec![], caps)
                .function("user.f")
                .is_err()
        );
        let plan = plan_with(func(vec![], ret), vec![], NativeCaps::ALL);
        assert_eq!(
            plan.function("user.f").unwrap().ret.key(&plan),
            "fn(int)->int!null"
        );
        // Two list members: refused by shape, usable when the host names
        // the member.
        let two =
            Ty::Union(vec![Ty::List(Box::new(Ty::Int)), Ty::List(Box::new(Ty::String))].into());
        assert!(
            plan_of(func(vec![two.clone()], Ty::Int), vec![])
                .function("user.f")
                .is_err()
        );
        let caps = NativeCaps {
            union_member_index: true,
            ..NativeCaps::NONE
        };
        assert!(
            plan_with(func(vec![two], Ty::Int), vec![], caps)
                .function("user.f")
                .is_ok()
        );
    }

    /// A recursive alias is unrolled once, `unknown` where an alias being
    /// unrolled is reached again, as the library describes it (`depth(xs:
    /// RecList)` is `int | list<unknown>`); a class's fields unroll it on
    /// their own.
    #[test]
    fn recursive_aliases_unroll_once_like_the_library() {
        let origin = || Origin {
            source_file_path: "m.baml".into(),
            span_start: 0,
        };
        let alias = |n: &str, body: Ty| {
            (
                name(n),
                Symbol::TypeAlias(TypeAlias {
                    name: name(n),
                    resolves_to: body,
                    recursive: true,
                    origin: origin(),
                }),
            )
        };
        let r = |n: &str| Ty::TypeAlias(name(n));
        let list = |t: Ty| Ty::List(Box::new(t));
        // type RecList = int | RecList[]
        let rec = alias(
            "RecList",
            Ty::Union(vec![Ty::Int, list(r("RecList"))].into()),
        );
        // type MutualA = int | MutualB[]; type MutualB = string | MutualA[]
        let ma = alias(
            "MutualA",
            Ty::Union(vec![Ty::Int, list(r("MutualB"))].into()),
        );
        let mb = alias(
            "MutualB",
            Ty::Union(vec![Ty::String, list(r("MutualA"))].into()),
        );
        // type Tree = int | Holder; class Holder { inner: Tree }
        let tree = alias(
            "Tree",
            Ty::Union(vec![Ty::Int, Ty::Class(name("Holder"), Box::new([]))].into()),
        );
        let holder = Symbol::Class(crate::Class {
            explicit_name: None,
            constructible: true,
            name: name("Holder"),
            generic_params: vec![],
            docstring: None,
            properties: vec![crate::ClassProperty {
                explicit_name: None,
                name: BaseName::new("inner"),
                docstring: None,
                ty: r("Tree"),
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
            }],
            crossing: crate::ClassCrossing::Fields,
            json_omit_nulls: false,
            static_methods: vec![],
            instance_methods: vec![],
            origin: origin(),
        });
        let plan = plan_with(
            func(vec![r("RecList"), r("MutualA"), r("Tree")], r("RecList")),
            vec![rec, ma, mb, tree, (name("Holder"), holder)],
            NativeCaps::ALL,
        );
        let f = plan.function("user.f").unwrap();
        assert_eq!(f.params[0].1.key(&plan), "union(int|list(unknown))");
        assert_eq!(
            f.params[1].1.key(&plan),
            "union(int|list(union(list(unknown)|string)))"
        );
        assert_eq!(f.ret.key(&plan), "union(int|list(unknown))");
        // Reached from inside `Tree`'s unrolling, `Holder.inner` is `Tree`
        // unrolled again, not `unknown`.
        let holder = plan.class(&name("Holder"), &[]).unwrap();
        assert_eq!(holder.fields[0].1.key(&plan), "union(class:Holder|int)");
    }

    /// A union's members keep the order written; their wire numbers are
    /// the library's canonical order (rule 9: `int` before `string`, a
    /// class before a list).
    #[test]
    fn union_members_carry_their_wire_numbers() {
        let plan = plan_with(
            func(
                vec![Ty::Union(
                    vec![Ty::List(Box::new(Ty::Int)), Ty::String, Ty::Int].into(),
                )],
                Ty::Int,
            ),
            vec![],
            NativeCaps::ALL,
        );
        let f = plan.function("user.f").unwrap();
        let NTy::Union(i) = &f.params[0].1 else {
            panic!("{:?}", f.params[0].1)
        };
        assert_eq!(
            plan.unions[*i].members,
            vec![NTy::List(Box::new(NTy::Int)), NTy::String, NTy::Int]
        );
        assert_eq!(plan.unions[*i].numbers, vec![2, 1, 0]);
    }

    /// The underscore means nothing: a class with an underscore field crosses
    /// by its fields, underscore fields included; only an opaque (Rust-backed)
    /// class is a handle.
    #[test]
    fn a_class_with_an_underscore_field_crosses_by_its_fields() {
        let prop = |n: &str, ty: Ty| crate::ClassProperty {
            explicit_name: None,
            name: BaseName::new(n),
            docstring: None,
            ty,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
        };
        let class = |n: &str, crossing: crate::ClassCrossing| {
            Symbol::Class(crate::Class {
                explicit_name: None,
                constructible: true,
                name: name(n),
                generic_params: vec![],
                docstring: None,
                properties: vec![prop("_key", Ty::String), prop("label", Ty::Int)],
                crossing,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: Origin {
                    source_file_path: "m.baml".into(),
                    span_start: 0,
                },
            })
        };
        let plan = plan_with(
            func(
                vec![
                    Ty::Class(name("Secretish"), Box::new([])),
                    Ty::Class(name("Socketish"), Box::new([])),
                ],
                Ty::Int,
            ),
            vec![
                (
                    name("Secretish"),
                    class("Secretish", crate::ClassCrossing::Fields),
                ),
                (
                    name("Socketish"),
                    class("Socketish", crate::ClassCrossing::Opaque),
                ),
            ],
            NativeCaps::ALL,
        );
        let f = plan.function("user.f").unwrap();
        assert_eq!(f.params[0].1, NTy::Class(name("Secretish"), vec![]));
        assert_eq!(f.params[1].1, NTy::Handle(name("Socketish")));
        let c = plan.class(&name("Secretish"), &[]).unwrap();
        assert_eq!(
            c.fields.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["_key", "label"]
        );
    }

    #[test]
    fn json_is_the_flat_union_the_library_describes() {
        let json = Name::new(
            BaseName::new("baml"),
            vec![BaseName::new("json")],
            BaseName::new("json"),
        );
        let plan = plan_of(func(vec![Ty::TypeAlias(json.clone())], Ty::Int), vec![]);
        let f = plan.function("user.f").unwrap();
        let t = &f.params[0].1;
        assert_eq!(
            t.key(&plan),
            "opt(union(bigint|bool|float|int|list(unknown)|map(string,unknown)|string))"
        );
        let NTy::Optional(inner) = t else {
            panic!("{t:?}")
        };
        let NTy::Union(i) = **inner else {
            panic!("{inner:?}")
        };
        assert!(plan.unions[i].json);
        // `json?` is `json`; next to another member it is refused.
        let plan = plan_of(
            func(
                vec![Ty::Union(
                    vec![Ty::TypeAlias(json.clone()), Ty::Null].into(),
                )],
                Ty::Int,
            ),
            vec![],
        );
        assert_eq!(plan.function("user.f").unwrap().params[0].1, *t);
        let plan = plan_of(
            func(
                vec![Ty::Union(vec![Ty::TypeAlias(json), Ty::Bool].into())],
                Ty::Int,
            ),
            vec![],
        );
        assert!(plan.function("user.f").unwrap_err().contains("`json`"));
    }

    #[test]
    fn interface_type_arguments_that_reach_a_type_parameter_are_left_out() {
        let iface = |arg: Ty| Ty::Interface(name("Container"), Box::new([arg]), Box::new([]));
        let var = Ty::TypeVar(crate::ParamTy::new(0, "T".into()));
        let plan = plan_of(func(vec![iface(Ty::List(Box::new(var)))], Ty::Int), vec![]);
        let why = plan
            .unsupported()
            .find(|(f, _)| *f == "user.f")
            .map(|(_, r)| r.to_string());
        assert!(why.is_some_and(|r| r.contains("type parameter")));

        let plan = plan_of(func(vec![iface(Ty::Int)], Ty::Int), vec![]);
        assert_eq!(plan.function("user.f").unwrap().params[0].1, NTy::Any);
    }

    #[test]
    fn bigint_literals_are_members_of_their_own_and_nullable_unions_are_optional() {
        let lit = |i: i64| Ty::Literal(Literal::Bigint(i.into()), Freshness::Regular);
        let plan = plan_of(
            func(
                vec![Ty::Union(vec![lit(1), lit(2)].into())],
                Ty::Union(vec![Ty::Int, Ty::String, Ty::Null].into()),
            ),
            vec![],
        );
        let f = plan.function("user.f").unwrap();
        // Two literal members, as `describe` lists them (format 4).
        let NTy::Union(u) = f.params[0].1 else {
            panic!("expected a union, got {:?}", f.params[0].1)
        };
        assert_eq!(
            plan.unions[u].members,
            vec![
                NTy::BigintLit(vec!["1".into()]),
                NTy::BigintLit(vec!["2".into()])
            ]
        );
        assert_eq!(f.params[0].1.key(&plan), "union(lit:1n|lit:2n)");
        assert!(matches!(&f.ret, NTy::Optional(inner) if matches!(**inner, NTy::Union(_))));

        // A plain `bigint` keeps the literals next to it, as the library does.
        let plan = plan_of(
            func(
                vec![Ty::Union(vec![lit(1), Ty::Bigint, lit(2)].into())],
                Ty::Int,
            ),
            vec![],
        );
        assert_eq!(
            plan.function("user.f").unwrap().params[0].1.key(&plan),
            "union(bigint|lit:1n|lit:2n)"
        );
    }

    #[test]
    fn union_members_by_wire_order_follows_canonical_numbers() {
        let u = Ty::Union(vec![Ty::String, Ty::Int, Ty::Null].into());
        let plan = plan_of(func(vec![], u), vec![]);
        let ret = &plan.function("user.f").unwrap().ret;
        let NTy::Optional(inner) = ret else {
            panic!("expected Optional(Union), got {ret:?}");
        };
        let NTy::Union(u_idx) = inner.as_ref() else {
            panic!("expected Union, got {inner:?}");
        };
        let ordered = plan.unions[*u_idx].members_by_wire_order();
        assert_eq!(ordered.len(), 2);
        assert_eq!(ordered[0], (0, &NTy::Int));
        assert_eq!(ordered[1], (1, &NTy::String));
    }

    #[test]
    fn parametric_nty_substitution_and_keys() {
        let plan = NativePlan::default();
        let tp = NTy::TypeParam("T".to_string());
        let list_t = NTy::List(Box::new(tp));
        assert_eq!(list_t.key(&plan), "list(tp:T)");
        let inst = NTy::List(Box::new(NTy::Int));
        assert_eq!(inst.key(&plan), "list(int)");
        assert_eq!(NTy::TypeVal.key(&plan), "type");
        assert_eq!(
            NTy::Future(Box::new(NTy::String), Box::new(NThrows::Never)).key(&plan),
            "future(string)!null"
        );
    }

    #[test]
    fn functions_the_library_cannot_run_say_why_without_capabilities() {
        let plan = plan_of(
            func(
                vec![Ty::Function {
                    params: Box::new([]),
                    ret: Box::new(Ty::Int),
                    throws: Box::new(Ty::Never),
                }],
                Ty::Int,
            ),
            vec![],
        );
        let err = plan.function("user.f").unwrap_err();
        assert!(err.contains("function values need handles"), "{err}");
    }

    #[test]
    fn a_union_through_an_alias_is_flattened_like_the_library() {
        // type AB = int | string; f(x: AB | bool)
        let ab = Symbol::TypeAlias(TypeAlias {
            name: name("AB"),
            resolves_to: Ty::Union(vec![Ty::Int, Ty::String].into()),
            recursive: false,
            origin: Origin {
                source_file_path: "m.baml".into(),
                span_start: 0,
            },
        });
        let plan = plan_of(
            func(
                vec![Ty::Union(vec![Ty::TypeAlias(name("AB")), Ty::Bool].into())],
                Ty::Int,
            ),
            vec![(name("AB"), ab)],
        );
        let f = plan.function("user.f").unwrap();
        let NTy::Union(u) = f.params[0].1 else {
            panic!("{:?}", f.params[0])
        };
        assert_eq!(
            plan.unions[u].members,
            vec![NTy::Int, NTy::String, NTy::Bool]
        );
    }

    #[test]
    fn check_keys_carry_literal_values_and_sort_union_members() {
        let lit = |s: &str| Ty::Literal(Literal::String(s.into()), Freshness::Regular);
        let plan = plan_of(
            func(
                vec![Ty::Union(vec![lit("red"), lit("green")].into())],
                Ty::List(Box::new(Ty::Union(vec![Ty::String, Ty::Int].into()))),
            ),
            vec![],
        );
        assert_eq!(
            plan.shapes_json(|_| Some("f".into())),
            r#"{"classes":[],"functions":[["f",["a0"],["union(lit:\"green\"|lit:\"red\")"],"list(union(int|string))",[]]]}"#
        );
    }
}
