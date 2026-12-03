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
//!   classes, enums, recursive aliases and unions need a codec;
//! - a key per union member ([`NTy::key`]) that the generated runtime matches
//!   against the library's `describe` to learn the member order the library
//!   writes (the program's types do not fix it; see [`NUnion`]).
//!
//! Function ids and type ids are positions in `describe`, stable for one
//! build only, so generated code never hard-codes them: it looks names up
//! when the library loads.

use std::collections::{BTreeMap, HashMap};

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
    /// `null`: no bytes.
    Null,
    /// A literal type: no bytes, the type says the value.
    Literal(Literal),
    /// A class crossing by its fields: each field in declaration order.
    Class(Name),
    /// An enum: a `u32` variant index in declaration order.
    Enum(Name),
    /// `T?`: a presence byte, then `T`.
    Optional(Box<NTy>),
    List(Box<NTy>),
    Map(Box<NTy>, Box<NTy>),
    Tuple(Vec<NTy>),
    /// A union, by its index in [`NativePlan::unions`]. Library to host: a
    /// `u32` member index, then the member. Host to library: the
    /// self-describing form.
    Union(usize),
    /// The self-describing form: `unknown`, an interface, a type variable,
    /// and a recursive alias inside its own expansion (the library expands
    /// a recursive alias one level and reads the inner references as
    /// `unknown`: `type RecList = int | RecList[]` is `int | unknown[]`).
    Any,
}

/// One union the generated code reads or writes.
///
/// The library writes a union as a member index "in the order `describe`
/// lists the members". That order comes from the compiler's type objects,
/// not from the source, so the generated code carries a key per member and
/// matches them against `describe` at load time.
#[derive(Clone, Debug)]
pub struct NUnion {
    /// Members in source order, `null` excluded (a nullable union is an
    /// [`NTy::Optional`] around it).
    pub members: Vec<NTy>,
}

/// A shape on the decoding side (library to host), where each union
/// occurrence has its own id: the library may order the members of the same
/// union differently at two places (a parameter and the result of one
/// function do differ), so the generated runtime learns one member order per
/// occurrence, from `describe`, through [`NativePlan::sites_json`].
#[derive(Clone, Debug)]
pub enum DTy {
    /// Anything without a nested union: primitives, literals, classes and
    /// enums (decoded by their own codec), `Any`.
    Leaf(NTy),
    Opt(Box<DTy>),
    List(Box<DTy>),
    Map(Box<DTy>, Box<DTy>),
    Tuple(Vec<DTy>),
    /// A union occurrence: its id, and its members in source order.
    Union {
        id: usize,
        members: Vec<DTy>,
    },
}

/// One class the generated code encodes or decodes.
#[derive(Clone, Debug)]
pub struct NClass {
    pub name: Name,
    /// `(BAML field name, shape)` in declaration order.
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
    /// Parameter shapes, in order.
    pub params: Vec<NTy>,
    pub ret: NTy,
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
    /// Decoding shapes of each supported function's result, by FQN.
    pub returns: BTreeMap<String, DTy>,
    /// Decoding shapes of each class's fields, in declaration order.
    pub class_fields: BTreeMap<Name, Vec<DTy>>,
    /// Number of union occurrences on the decoding side (ids `0..n`).
    pub union_occurrences: usize,
}

/// The name `describe` gives a function or type of the program: the
/// program's own items without their package (`raises_test.ParseError`),
/// other packages' items with it (`baml.panics.UserPanic`).
pub fn describe_name(name: &Name) -> String {
    name.render_dotted(true)
}

impl NativePlan {
    /// Builds the plan for every function of `pool`.
    pub fn build(pool: &SymbolPool) -> Self {
        let mut b = Builder {
            pool,
            plan: NativePlan::default(),
            class_state: HashMap::new(),
            expanding: Vec::new(),
            enum_index: HashMap::new(),
            union_index: HashMap::new(),
        };
        let mut entries: Vec<(&Name, &Symbol)> = pool.iter().collect();
        entries.sort_by_key(|(name, _)| *name);
        for (name, symbol) in entries {
            match symbol {
                Symbol::Function(f) => {
                    let result = b.function(name, f, false);
                    b.plan.functions.insert(name.to_string(), result);
                }
                Symbol::Class(c) => {
                    for m in c.static_methods.iter().chain(&c.instance_methods) {
                        let result = b.function(name, m, true);
                        b.plan
                            .functions
                            .insert(format!("{name}.{}", m.name), result);
                    }
                }
                _ => {}
            }
        }
        let mut plan = b.plan;
        plan.assign_decode_shapes(pool);
        plan
    }

    fn assign_decode_shapes(&mut self, pool: &SymbolPool) {
        let mut next = 0usize;
        let classes: Vec<(Name, Vec<NTy>)> = self
            .classes
            .iter()
            .map(|c| {
                (
                    c.name.clone(),
                    c.fields.iter().map(|(_, t)| t.clone()).collect(),
                )
            })
            .collect();
        for (name, fields) in classes {
            let shapes = fields.iter().map(|t| self.dty(t, &mut next)).collect();
            self.class_fields.insert(name, shapes);
        }
        let returns: Vec<(String, NTy)> = self
            .functions
            .iter()
            .filter_map(|(fqn, f)| f.as_ref().ok().map(|f| (fqn.clone(), f.ret.clone())))
            .collect();
        for (fqn, ret) in returns {
            let shape = self.dty(&ret, &mut next);
            self.returns.insert(fqn, shape);
        }
        self.union_occurrences = next;
        let _ = pool;
    }

    fn dty(&self, t: &NTy, next: &mut usize) -> DTy {
        match t {
            NTy::Optional(inner) => DTy::Opt(Box::new(self.dty(inner, next))),
            NTy::List(inner) => DTy::List(Box::new(self.dty(inner, next))),
            NTy::Map(k, v) => DTy::Map(Box::new(self.dty(k, next)), Box::new(self.dty(v, next))),
            NTy::Tuple(items) => DTy::Tuple(items.iter().map(|t| self.dty(t, next)).collect()),
            NTy::Union(i) => {
                let id = *next;
                *next += 1;
                let members = self.unions[*i]
                    .members
                    .clone()
                    .iter()
                    .map(|m| self.dty(m, next))
                    .collect();
                DTy::Union { id, members }
            }
            leaf => DTy::Leaf(leaf.clone()),
        }
    }

    /// The decoding union occurrences as JSON, for the generated runtime to
    /// walk next to `describe` when the library loads:
    /// `[[owner, shape], ...]`, where `owner` is `["r", "<function>"]` (a
    /// result) or `["f", "<class>", <field index>]`, and `shape` is `0` (no
    /// union inside), `["o", s]`, `["l", s]`, `["m", k, v]`, `["t", [s...]]`
    /// or `["u", id, [member keys], [member shapes]]`. Names are `describe`
    /// names; only shapes with a union are listed.
    pub fn sites_json(&self, function_describe_name: impl Fn(&str) -> Option<String>) -> String {
        let mut sites = Vec::new();
        for (name, fields) in &self.class_fields {
            for (i, d) in fields.iter().enumerate() {
                if let Some(shape) = self.shape_json(d) {
                    sites.push(serde_json::json!([["f", describe_name(name), i], shape]));
                }
            }
        }
        for (fqn, d) in &self.returns {
            if let (Some(shape), Some(fname)) = (self.shape_json(d), function_describe_name(fqn)) {
                sites.push(serde_json::json!([["r", fname], shape]));
            }
        }
        serde_json::Value::Array(sites).to_string()
    }

    fn shape_json(&self, d: &DTy) -> Option<serde_json::Value> {
        use serde_json::json;
        Some(match d {
            DTy::Leaf(_) => return None,
            DTy::Opt(t) => json!(["o", self.shape_json(t)?]),
            DTy::List(t) => json!(["l", self.shape_json(t)?]),
            DTy::Map(k, v) => {
                let (k, v) = (self.shape_json(k), self.shape_json(v));
                if k.is_none() && v.is_none() {
                    return None;
                }
                json!(["m", k.unwrap_or(json!(0)), v.unwrap_or(json!(0))])
            }
            DTy::Tuple(items) => {
                let shapes: Vec<_> = items.iter().map(|t| self.shape_json(t)).collect();
                if shapes.iter().all(Option::is_none) {
                    return None;
                }
                json!([
                    "t",
                    shapes
                        .into_iter()
                        .map(|s| s.unwrap_or(json!(0)))
                        .collect::<Vec<_>>()
                ])
            }
            DTy::Union { id, members } => json!([
                "u",
                id,
                members.iter().map(|m| self.dkey(m)).collect::<Vec<_>>(),
                members
                    .iter()
                    .map(|m| self.shape_json(m).unwrap_or(json!(0)))
                    .collect::<Vec<_>>()
            ]),
        })
    }

    fn dkey(&self, d: &DTy) -> String {
        self.ntykey(d).key(self)
    }

    /// The `NTy` a decoding shape stands for (for its key).
    fn ntykey(&self, d: &DTy) -> NTy {
        match d {
            DTy::Leaf(t) => t.clone(),
            DTy::Opt(t) => NTy::Optional(Box::new(self.ntykey(t))),
            DTy::List(t) => NTy::List(Box::new(self.ntykey(t))),
            DTy::Map(k, v) => NTy::Map(Box::new(self.ntykey(k)), Box::new(self.ntykey(v))),
            DTy::Tuple(items) => NTy::Tuple(items.iter().map(|t| self.ntykey(t)).collect()),
            DTy::Union { members, .. } => {
                let members: Vec<NTy> = members.iter().map(|m| self.ntykey(m)).collect();
                match self.unions.iter().position(|u| u.members == members) {
                    Some(i) => NTy::Union(i),
                    None => NTy::Any,
                }
            }
        }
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

    pub fn class(&self, name: &Name) -> Option<&NClass> {
        self.classes.iter().find(|c| &c.name == name)
    }

    pub fn enum_(&self, name: &Name) -> Option<&NEnum> {
        self.enums.iter().find(|e| &e.name == name)
    }

    /// The reasons functions were left out, for skip warnings: `(fqn, local,
    /// reason)`.
    pub fn unsupported(&self) -> impl Iterator<Item = (&str, &str)> {
        self.functions
            .iter()
            .filter_map(|(fqn, r)| r.as_ref().err().map(|e| (fqn.as_str(), e.as_str())))
    }
}

impl NTy {
    /// A key for this shape that the generated runtime can also compute from
    /// a `describe` type tree, to match union members by structure. Nested
    /// shapes below depth 3 are `*` (recursive aliases have no end).
    pub fn key(&self, plan: &NativePlan) -> String {
        self.key_at(plan, 0)
    }

    fn key_at(&self, plan: &NativePlan, depth: usize) -> String {
        if depth > 3 {
            return "*".to_string();
        }
        let d = depth + 1;
        match self {
            NTy::Int => "int".into(),
            NTy::Float => "float".into(),
            NTy::Bool => "bool".into(),
            NTy::String => "string".into(),
            NTy::Bytes => "bytes".into(),
            NTy::Bigint => "bigint".into(),
            NTy::Null => "null".into(),
            NTy::Any => "unknown".into(),
            NTy::Literal(lit) => literal_key(lit),
            NTy::Class(n) => format!("class:{}", describe_name(n)),
            NTy::Enum(n) => format!("enum:{}", describe_name(n)),
            NTy::Optional(t) => format!("opt({})", t.key_at(plan, d)),
            NTy::List(t) => format!("list({})", t.key_at(plan, d)),
            NTy::Map(k, v) => format!("map({},{})", k.key_at(plan, d), v.key_at(plan, d)),
            NTy::Tuple(items) => format!(
                "tuple({})",
                items
                    .iter()
                    .map(|t| t.key_at(plan, d))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            NTy::Union(i) => format!(
                "union({})",
                plan.unions[*i]
                    .members
                    .iter()
                    .map(|t| t.key_at(plan, d))
                    .collect::<Vec<_>>()
                    .join("|")
            ),
        }
    }
}

impl NTy {
    /// The full structural key of this shape, for checking a library against
    /// the SDK when it loads: no depth limit (classes appear by name and are
    /// checked on their own, and the library reads a recursive alias inside
    /// itself as `unknown`, so keys are finite), literals with their values,
    /// and union members sorted (the library orders them per site). The
    /// generated runtime computes the same key from `describe`.
    pub fn check_key(&self, plan: &NativePlan) -> String {
        match self {
            NTy::Optional(t) => format!("opt({})", t.check_key(plan)),
            NTy::List(t) => format!("list({})", t.check_key(plan)),
            NTy::Map(k, v) => format!("map({},{})", k.check_key(plan), v.check_key(plan)),
            NTy::Tuple(items) => format!(
                "tuple({})",
                items
                    .iter()
                    .map(|t| t.check_key(plan))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            NTy::Union(i) => {
                let mut members: Vec<String> = plan.unions[*i]
                    .members
                    .iter()
                    .map(|t| t.check_key(plan))
                    .collect();
                members.sort();
                format!("union({})", members.join("|"))
            }
            leaf => leaf.key(plan),
        }
    }
}

impl NativePlan {
    /// `[[describe name, [field check keys]], ...]` for every class with a
    /// codec, and `[[function describe name, [param keys], result key], ...]`
    /// for every supported function, as JSON for the generated runtime.
    pub fn shapes_json(&self, function_describe_name: impl Fn(&str) -> Option<String>) -> String {
        let classes: Vec<serde_json::Value> = self
            .classes
            .iter()
            .map(|c| {
                serde_json::json!([
                    describe_name(&c.name),
                    c.fields
                        .iter()
                        .map(|(_, t)| t.check_key(self))
                        .collect::<Vec<_>>()
                ])
            })
            .collect();
        let functions: Vec<serde_json::Value> = self
            .functions
            .iter()
            .filter_map(|(fqn, f)| {
                let f = f.as_ref().ok()?;
                Some(serde_json::json!([
                    function_describe_name(fqn)?,
                    f.params
                        .iter()
                        .map(|t| t.check_key(self))
                        .collect::<Vec<_>>(),
                    f.ret.check_key(self)
                ]))
            })
            .collect();
        serde_json::json!({ "classes": classes, "functions": functions }).to_string()
    }
}

/// `lit:<JSON>`; float literals are all `lit:float` (JSON loses the
/// difference between `1` and `1.0` in some hosts).
fn literal_key(lit: &Literal) -> String {
    match lit {
        Literal::Int(i) => format!("lit:{i}"),
        Literal::Bigint(i) => format!("lit:{i}"),
        Literal::Float(_) => "lit:float".into(),
        Literal::Bool(b) => format!("lit:{b}"),
        Literal::String(s) => format!(
            "lit:{}",
            serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
        ),
    }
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
    class_state: HashMap<Name, Result<State, String>>,
    /// Recursive aliases being expanded right now (reset inside a class:
    /// a class field's type is expanded afresh).
    expanding: Vec<Name>,
    enum_index: HashMap<Name, usize>,
    union_index: HashMap<Vec<NTy>, usize>,
}

impl Builder<'_> {
    fn function(&mut self, name: &Name, f: &Function, method: bool) -> Result<NFunction, String> {
        if method {
            return Err(
                "methods are not exported by the native library (free functions only)".into(),
            );
        }
        if !name.is_local() {
            return Err(format!(
                "the native library exports the project's own functions only, not package `{}`",
                name.package()
            ));
        }
        if name.name().as_str().contains('@') {
            return Err("LLM spec and stream companions do not compile natively yet".into());
        }
        if f.arguments.iter().any(|a| a.injected) {
            return Err("LLM functions do not compile natively yet".into());
        }
        // Lower into a scratch copy first, so a function that fails halfway
        // leaves no classes or unions behind for the emitters.
        let snapshot = (
            self.plan.classes.len(),
            self.plan.enums.len(),
            self.plan.unions.len(),
        );
        let result = (|| {
            let mut params = Vec::new();
            for a in &f.arguments {
                params.push(
                    self.lower(&a.ty)
                        .map_err(|e| format!("parameter `{}`: {e}", a.name))?,
                );
            }
            let ret = match &f.return_type {
                Ty::Never => NTy::Null,
                t => self.lower(t).map_err(|e| format!("return type: {e}"))?,
            };
            Ok(NFunction { params, ret })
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

    fn rollback(&mut self, (classes, enums, unions): (usize, usize, usize)) {
        for c in self.plan.classes.drain(classes..) {
            self.class_state.remove(&c.name);
        }
        for e in self.plan.enums.drain(enums..) {
            self.enum_index.remove(&e.name);
        }
        let dropped: Vec<NUnion> = self.plan.unions.drain(unions..).collect();
        for u in dropped {
            self.union_index.remove(&u.members);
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
            // literal form for it).
            Ty::Literal(Literal::Bigint(_), _) => NTy::Bigint,
            Ty::Literal(lit, _) => NTy::Literal(lit.clone()),
            Ty::Media(_) => return Err("media values do not cross the native library yet".into()),
            Ty::Class(name, _) => self.class(name)?,
            Ty::Enum(name) | Ty::EnumVariant(name, _) => self.enum_(name)?,
            Ty::Interface(..) | Ty::TypeVar(_) | Ty::Unknown => NTy::Any,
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
                for m in members {
                    match m {
                        Ty::Null => nullable = true,
                        m => {
                            // Members can meet after lowering (two bigint
                            // literals are both `bigint`).
                            let m = self.lower(m)?;
                            // A member that is itself a union (through an
                            // alias) joins this one: the library flattens it.
                            let flat = match m {
                                NTy::Union(j) => self.plan.unions[j].members.clone(),
                                m => vec![m],
                            };
                            for m in flat {
                                if m == NTy::Null {
                                    nullable = true;
                                } else if let NTy::Optional(inner) = m {
                                    nullable = true;
                                    if !out.contains(&*inner) {
                                        out.push(*inner);
                                    }
                                } else if !out.contains(&m) {
                                    out.push(m);
                                }
                            }
                        }
                    }
                }
                let inner = match out.len() {
                    0 => NTy::Null,
                    1 => out.pop().expect("one member"),
                    _ => NTy::Union(self.union(out)),
                };
                if nullable && inner != NTy::Null {
                    NTy::Optional(Box::new(inner))
                } else {
                    inner
                }
            }
            Ty::TypeAlias(name) => self.alias(name)?,
            Ty::Function { .. } => {
                return Err("function values need handles, not supported natively yet".into());
            }
            Ty::Future(..) => {
                return Err("futures need handles, not supported natively yet".into());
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

    fn union(&mut self, members: Vec<NTy>) -> usize {
        if let Some(&i) = self.union_index.get(&members) {
            return i;
        }
        let i = self.plan.unions.len();
        self.union_index.insert(members.clone(), i);
        self.plan.unions.push(NUnion { members });
        i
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

    fn class(&mut self, name: &Name) -> Result<NTy, String> {
        match self.class_state.get(name) {
            Some(Ok(_)) => return Ok(NTy::Class(name.clone())),
            Some(Err(e)) => return Err(e.clone()),
            None => {}
        }
        let Some(Symbol::Class(c)) = self.pool.get(name) else {
            return Err(format!("class `{name}` is not in the program"));
        };
        let refuse = |why: &str| Err(format!("class `{name}` {why}"));
        match c.crossing {
            ClassCrossing::Fields => {}
            ClassCrossing::Media(_) => {
                return refuse("is media, which does not cross natively yet");
            }
            _ => return refuse("crosses as a handle, not supported natively yet"),
        }
        if c.properties
            .iter()
            .any(|p| p.name.as_str().starts_with('_'))
        {
            return refuse("has a private field, so it crosses as a handle (not supported yet)");
        }
        self.class_state.insert(name.clone(), Ok(State::Visiting));
        let mut fields = Vec::new();
        let expanding = std::mem::take(&mut self.expanding);
        for p in &c.properties {
            match self.lower(&p.ty) {
                Ok(t) => fields.push((p.name.to_string(), t)),
                Err(e) => {
                    self.expanding = expanding;
                    let e = format!("class `{name}` field `{}`: {e}", p.name);
                    self.class_state.insert(name.clone(), Err(e.clone()));
                    return Err(e);
                }
            }
        }
        self.expanding = expanding;
        self.class_state.insert(name.clone(), Ok(State::Done));
        self.plan.classes.push(NClass {
            name: name.clone(),
            fields,
        });
        Ok(NTy::Class(name.clone()))
    }

    fn alias(&mut self, name: &Name) -> Result<NTy, String> {
        let Some(Symbol::TypeAlias(a)) = self.pool.get(name) else {
            return Err(format!("alias `{name}` is not in the program"));
        };
        if !a.recursive {
            let target = a.resolves_to.clone();
            return self.lower(&target);
        }
        if !self.expanding.is_empty() {
            return Ok(NTy::Any);
        }
        self.expanding.push(name.clone());
        let target = a.resolves_to.clone();
        let result = self.lower(&target);
        self.expanding.pop();
        result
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
                    injected: false,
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
        let mut pool = SymbolPool::new();
        pool.insert(name("f"), f);
        pool.extend(extra);
        NativePlan::build(&pool)
    }

    #[test]
    fn recursive_alias_is_expanded_once_with_inner_references_unknown() {
        // type RecList = int | RecList[]
        let rec = Symbol::TypeAlias(TypeAlias {
            name: name("RecList"),
            resolves_to: Ty::Union(
                vec![Ty::Int, Ty::List(Box::new(Ty::TypeAlias(name("RecList"))))].into(),
            ),
            recursive: true,
            origin: Origin {
                source_file_path: "m.baml".into(),
                span_start: 0,
            },
        });
        let plan = plan_of(
            func(vec![], Ty::TypeAlias(name("RecList"))),
            vec![(name("RecList"), rec)],
        );
        let f = plan.function("user.f").unwrap();
        let NTy::Union(u) = f.ret else {
            panic!("{:?}", f.ret)
        };
        assert_eq!(
            plan.unions[u].members,
            vec![NTy::Int, NTy::List(Box::new(NTy::Any))]
        );
        assert_eq!(f.ret.key(&plan), "union(int|list(unknown))");
    }

    #[test]
    fn bigint_literals_cross_as_bigint_and_nullable_unions_are_optional() {
        let lit = |i: i64| Ty::Literal(Literal::Bigint(i.into()), Freshness::Regular);
        let plan = plan_of(
            func(
                vec![Ty::Union(vec![lit(1), lit(2)].into())],
                Ty::Union(vec![Ty::Int, Ty::String, Ty::Null].into()),
            ),
            vec![],
        );
        let f = plan.function("user.f").unwrap();
        assert_eq!(f.params, vec![NTy::Bigint]);
        assert!(matches!(&f.ret, NTy::Optional(inner) if matches!(**inner, NTy::Union(_))));
    }

    #[test]
    fn each_union_on_the_decoding_side_has_its_own_occurrence() {
        let u = Ty::Union(vec![Ty::Int, Ty::String].into());
        let plan = plan_of(func(vec![u.clone()], Ty::List(Box::new(u))), vec![]);
        // One encoder for the member list, one decoding occurrence in the
        // result.
        assert_eq!(plan.unions.len(), 1);
        assert_eq!(plan.union_occurrences, 1);
        assert_eq!(
            plan.sites_json(|_| Some("f".into())),
            r#"[[["r","f"],["l",["u",0,["int","string"],[0,0]]]]]"#
        );
    }

    #[test]
    fn functions_the_library_cannot_run_say_why() {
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
        let NTy::Union(u) = f.params[0] else {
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
            r#"{"classes":[],"functions":[["f",["union(lit:\"green\"|lit:\"red\")"],"list(union(int|string))"]]}"#
        );
    }
}
