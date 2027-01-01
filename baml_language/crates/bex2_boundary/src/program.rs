//! The type model: every fact about the program's functions and types that
//! the rest of the library reads, built once at `baml_lib_init`.
//!
//! The decoder, the encoder, the library and the host
//! functions read types only through [`Program`], [`Function`], [`TypeDef`]
//! and [`Ty`]. Nobody outside this file looks at `TypeObject`, `RealizedTy`,
//! `TyTemplate` or the export table.
//!
//! Sources:
//! - the run-time export table `baml_export_table` (`bex2_abi::ExportTable`):
//!   the types it lists (the root package's, then the classes `baml pack`
//!   keeps for hosts: `baml.errors.HostCallable`, `baml.host.Value`, the
//!   `baml.panics` classes), function names, docs, parameter names and
//!   types, `has_default`, the result and throws types, the trampoline.
//!   Every type there is a `TypeObject` whose `ty` is a
//!   `RealizedTy<TypeHead>`; class, enum and interface heads point at their
//!   run-time objects;
//! - the class and enum objects themselves: fields in order (their types are
//!   `TyTemplate`s naming classes by qualified name, resolved here through
//!   the owning package and its dependencies, as `bex2_runtime::json` does),
//!   variants in order;
//! - the pack-time manifest (`manifest.rs`): qualified names, may-wait,
//!   which class a method belongs to, type parameters (a `TypeObject` cannot
//!   hold a type variable, so a generic function's signature comes from the
//!   manifest's templates), what was left out of the library and why.
//!
//! Unions are flattened here, once, by the rule of the README ("Unions and
//! optionals"): a [`Ty`] never holds a union inside a union, and null is
//! always one [`Ty::Optional`] around the rest.
//!
//! Type ids: first the types the export table lists, in its order, then
//! every other class, enum or interface a signature reaches, in the order
//! the walk over functions (parameters, result, throws, in function order)
//! and then over class fields meets them. Stable for one build.

use std::collections::HashMap;

use baml_type::{Literal, RealizedFunctionParamTy, RealizedTy, TyTemplate};
use bex2_abi::{ExportTable, TrampolineFn};
use bex2_heap_types::{
    ClassObject, EnumObject, InterfaceObject, Object, ObjectHeader, ObjectLayout, PackageObject,
    ThinPtr, TypeAliasObject, TypeHead, TypeObject,
};
use serde_json::Value as Json;

use crate::manifest::{ClassExportManifest, Manifest, NotExported};

pub type FuncId = u32;
pub type TypeId = u32;

pub const HOST_VALUE_CLASS: &str = "baml.host.Value";

/// A declared type, as the byte format sees it (flat unions, one optional).
#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    Bigint,
    /// A literal type: the bytes carry nothing (a bigint literal carries the
    /// bigint), the type says the value.
    Literal(Lit),
    Class(TypeId),
    /// A class that crosses as a handle: a Rust-backed class (`rust class`).
    Opaque(TypeId),
    Enum(TypeId),
    EnumVariant(TypeId, u32),
    /// A BAML interface with optional generic type arguments and associated-type bindings.
    Interface(TypeId, Vec<Ty>, Vec<(String, Ty)>),
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Tuple(Vec<Ty>),
    /// `T?`: one presence byte, then `T` (never a second optional inside).
    Optional(Box<Ty>),
    /// Two or more flat members, none of them null, an optional or a union.
    Union(Vec<Ty>),
    Function(Box<FnTy>),
    Future(Box<Ty>, Box<Ty>),
    HostValue,
    Unknown,
    Never,
    /// The self-reference of a recursive alias, a resource or prompt type, a
    /// type the library cannot name: no value is accepted from a host there.
    Erased,
    /// `reflect.Type`: refused in both directions.
    Type,
    /// The i-th type parameter of the enclosing generic
    /// declaration:
    /// - in a function's signature, slot `i` of the function's frame, as
    ///   listed by [`Function::type_param_names`]. For a method of a generic
    ///   class the frame's slots are the class's parameters first, then the
    ///   method's own (the order the compiler gives the callee frame);
    /// - in the fields of a generic class's [`TypeDef`], the class's i-th
    ///   parameter.
    ///
    /// With no enclosing instantiation the codec treats it as [`Ty::Erased`].
    TypeParam(u32),
    /// An instantiated generic class: the class (whose
    /// `TypeDef` has `type_params > 0`) and its type arguments, as many as
    /// the class has parameters ([`Ty::Erased`] where one is not known).
    Generic(TypeId, Vec<Ty>),
    /// An occurrence of recursive type alias `i` (`json`, ...) that the
    /// export table expands: on the wire and in `describe` it is `body`
    /// (the alias unrolled once, its self-references [`Ty::AliasRef`]); the
    /// codec checks a value there against the alias, at every depth.
    Alias(u32, Box<Ty>),
    /// A self-reference of recursive alias `i` inside its own expansion:
    /// self-describing on the wire and `unknown` in `describe`, as the export
    /// table has it, and checked against the alias ([`Program::alias_body`]).
    AliasRef(u32),
    /// An associated-type projection whose base is not known yet (`T.Item`
    /// with `T extends Source`, `Item` not pinned): erased until a
    /// substitution makes the base match one of the implementors, then that
    /// implementor's binding (see [`Projection`]).
    Projection(Box<Ty>, Box<Projection>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Projection {
    /// `(implementor pattern, binding)`. The implementation's own type
    /// parameters are `Ty::TypeParam` here, slots of the implementation's
    /// frame, never of the function's: matching the pattern against the
    /// base binds them (`Wrap<U>` against `Wrap<int>`: `U = int`), then the
    /// binding is substituted (`U[]`: `int[]`).
    pub impls: Vec<(Ty, Ty)>,
    pub member: String,
}

impl Projection {
    /// The binding for a base whose nominal head is known: an implementor
    /// with no type parameter equal to it first, else the first matching
    /// pattern. Non-concrete bases only match non-blanket patterns so generic
    /// default interface methods (e.g. `<Peekable<T, E> as Iterator>.map`)
    /// resolve `Self.Item` to `T` rather than erasing it.
    fn resolve(&self, base: &Ty) -> Option<Ty> {
        if matches!(base, Ty::TypeParam(_) | Ty::Erased | Ty::Projection(..)) {
            return None;
        }
        let base_concrete = concrete(base);
        if base_concrete
            && let Some((_, binding)) = self.impls.iter().find(|(p, _)| concrete(p) && p == base)
        {
            return Some(binding.clone());
        }
        self.impls.iter().find_map(|(pattern, binding)| {
            if !base_concrete && matches!(pattern, Ty::TypeParam(_)) {
                return None;
            }
            let mut bound: Vec<Option<Ty>> = Vec::new();
            if !unify(pattern, base, &mut bound) {
                return None;
            }
            let args: Vec<Ty> = bound.into_iter().collect::<Option<_>>()?;
            let t = Program::substitute(binding, &args);
            (!base_concrete || concrete(&t)).then_some(t)
        })
    }
}

pub fn concrete(t: &Ty) -> bool {
    match t {
        Ty::TypeParam(_) | Ty::Erased | Ty::Projection(..) => false,
        Ty::List(i) | Ty::Optional(i) => concrete(i),
        Ty::Map(k, v) | Ty::Future(k, v) => concrete(k) && concrete(v),
        Ty::Tuple(ts) | Ty::Union(ts) | Ty::Generic(_, ts) => ts.iter().all(concrete),
        Ty::Interface(_, args, assoc) => {
            args.iter().all(concrete) && assoc.iter().all(|(_, t)| concrete(t))
        }
        Ty::Function(f) => f.params.iter().all(concrete) && concrete(&f.ret) && concrete(&f.throws),
        _ => true,
    }
}

pub fn unresolved_projection(t: &Ty) -> Option<(&str, &Ty)> {
    match t {
        Ty::Projection(base, p) => {
            if concrete(base) {
                Some((p.member.as_str(), base))
            } else {
                unresolved_projection(base)
            }
        }
        Ty::List(i) | Ty::Optional(i) => unresolved_projection(i),
        Ty::Map(k, v) | Ty::Future(k, v) => {
            unresolved_projection(k).or_else(|| unresolved_projection(v))
        }
        Ty::Tuple(ts) | Ty::Union(ts) | Ty::Generic(_, ts) => {
            ts.iter().find_map(unresolved_projection)
        }
        Ty::Interface(_, args, assoc) => args
            .iter()
            .chain(assoc.iter().map(|(_, t)| t))
            .find_map(unresolved_projection),
        Ty::Function(f) => f
            .params
            .iter()
            .chain([&f.ret, &f.throws])
            .find_map(unresolved_projection),
        _ => None,
    }
}

fn unify(pattern: &Ty, actual: &Ty, bound: &mut Vec<Option<Ty>>) -> bool {
    let all = |xs: &[Ty], ys: &[Ty], bound: &mut Vec<Option<Ty>>| {
        xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| unify(x, y, bound))
    };
    match (pattern, actual) {
        (Ty::TypeParam(i), a) => {
            let i = *i as usize;
            if bound.len() <= i {
                bound.resize(i + 1, None);
            }
            match &bound[i] {
                Some(t) => t == a,
                None => {
                    bound[i] = Some(a.clone());
                    true
                }
            }
        }
        (Ty::Generic(x, xs), Ty::Generic(y, ys)) => x == y && all(xs, ys, bound),
        (Ty::Interface(x, xa, xassoc), Ty::Interface(y, ya, yassoc)) => {
            x == y
                && all(xa, ya, bound)
                && xassoc.len() == yassoc.len()
                && xassoc
                    .iter()
                    .zip(yassoc)
                    .all(|((xn, xt), (yn, yt))| xn == yn && unify(xt, yt, bound))
        }
        (Ty::List(x), Ty::List(y)) | (Ty::Optional(x), Ty::Optional(y)) => unify(x, y, bound),
        (Ty::Map(k, v), Ty::Map(k2, v2)) | (Ty::Future(k, v), Ty::Future(k2, v2)) => {
            unify(k, k2, bound) && unify(v, v2, bound)
        }
        (Ty::Tuple(xs), Ty::Tuple(ys)) | (Ty::Union(xs), Ty::Union(ys)) => all(xs, ys, bound),
        (Ty::Function(f), Ty::Function(g)) => {
            all(&f.params, &g.params, bound)
                && unify(&f.ret, &g.ret, bound)
                && unify(&f.throws, &g.throws, bound)
        }
        (p, a) => p == a,
    }
}

pub struct AliasDef {
    pub qualified_name: String,
    pub body: Ty,
    pub runtime: Option<ThinPtr<TypeAliasObject>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Int(i64),
    /// Decimal digits, `-` when negative.
    Bigint(String),
    Float(String),
    String(std::sync::Arc<str>),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FnTy {
    pub params: Vec<Ty>,
    /// Optional parameter layout when at least one parameter is optional (`?`):
    /// `None` for required positional parameters, `Some(name)` for optional named
    /// parameters. Empty when all parameters are required positional.
    pub param_layout: Vec<Option<String>>,
    pub ret: Ty,
    /// `Unknown` when the source wrote no `throws` clause.
    pub throws: Ty,
}

impl FnTy {
    /// Every type in it can be checked at run time (no type parameter or
    /// erased type anywhere; a function type or a future
    /// in it is checked as a handle issued under that type, at any depth), so
    /// a host function or a function handle is accepted there (`"exact"` in
    /// `describe`).
    pub fn exact(&self) -> bool {
        self.params.iter().all(checkable) && checkable(&self.ret) && checkable(&self.throws)
    }
}

fn checkable(t: &Ty) -> bool {
    match t {
        Ty::Function(f) => f.exact(),
        Ty::Future(v, e) => checkable(v) && checkable(e),
        Ty::TypeParam(_) | Ty::Erased | Ty::Projection(..) => false,
        Ty::List(i) | Ty::Optional(i) => checkable(i),
        Ty::Map(k, v) => checkable(k) && checkable(v),
        Ty::Tuple(ts) | Ty::Union(ts) | Ty::Generic(_, ts) => ts.iter().all(checkable),
        Ty::Interface(_, args, assoc) => {
            args.iter().all(checkable) && assoc.iter().all(|(_, t)| checkable(t))
        }
        _ => true,
    }
}

pub struct Param {
    pub name: String,
    pub ty: Ty,
    pub has_default: bool,
    /// Digest of the default expression (`default_digest` in `describe`).
    /// `None` today: the linked program keeps no default expression.
    pub default_digest: Option<u64>,
}

pub struct Function {
    pub name: String,
    pub qualified_name: String,
    pub doc: String,
    pub params: Vec<Param>,
    pub returns: Ty,
    pub throws: Ty,
    /// True when the function can sleep, await, spawn, do I/O or call a
    /// function value (pack-time analysis). Such a function never runs on a
    /// host thread.
    pub may_wait: bool,
    pub method_of: Option<TypeId>,
    pub type_params: u32,
    pub type_param_names: Vec<String>,
    pub trampoline: TrampolineFn,
    /// A derived function (`baml_lib_instantiate`): the generic function it
    /// instantiates and its type arguments, passed as type objects to the
    /// generic's `trampoline` at every call. Its own signature is already
    /// substituted and its `type_params` is 0.
    pub instance_of: Option<(FuncId, Vec<Ty>)>,
    pub bounds: Vec<Vec<Bound>>,
    pub implements: Option<ImplOf>,
    /// A default method's frame (`[Self, interface arguments.., own type
    /// parameters..]`) over this function's own type parameters: the type
    /// arguments its `trampoline` takes, after substituting the host's.
    pub frame: Option<Vec<Ty>>,
    /// Virtual interface method metadata (`<dyn Interface>.method`): when `Some`,
    /// `CallReq::decode` resolves the concrete trampoline and leading frame type
    /// arguments dynamically via `bex2_runtime::ops::resolve_virtual_trampoline`.
    pub virtual_method: Option<VirtualMethod>,
}

#[derive(Clone, Debug)]
pub struct VirtualMethod {
    pub iface_id: TypeId,
    pub method: String,
    pub method_idx: u32,
    pub iface_arity: u32,
}

unsafe extern "C" fn virtual_method_sentinel_trampoline(
    _worker: *mut std::ffi::c_void,
    _args: *const bex2_embed::heap::Value,
    _n_args: usize,
    _out: *mut bex2_embed::heap::Value,
    _type_args: *const bex2_embed::heap::Value,
    _n_type_args: usize,
) {
    unreachable!("virtual interface method trampoline must be resolved in CallReq::decode")
}

impl Function {
    pub fn fixed_type_args(&self) -> Option<&[Ty]> {
        match (&self.instance_of, &self.frame) {
            (Some((_, tys)), _) => Some(tys),
            (None, Some(frame)) if self.type_params == 0 => Some(frame),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImplOf {
    /// `Ty::Interface`, or `Ty::Erased` when the program has no run-time
    /// object for the interface.
    pub interface: Ty,
    pub args: Vec<Ty>,
    pub method: String,
    pub default: bool,
}

#[derive(Clone, Debug)]
pub struct Bound {
    /// `Ty::Interface`, or `Ty::Erased` when the program has no run-time
    /// object for the interface (the bound is then not checked).
    pub iface: Ty,
    pub args: Vec<Ty>,
    pub assoc: Vec<(String, Ty)>,
}

pub enum TypeKind {
    Class {
        fields: Vec<Field>,
        constructible: bool,
        /// False when `has_explicit_class_exports` is true and this class was
        /// registered internally (e.g. via projection metadata) without a
        /// `class_exports` entry: exposes no fields, forbids host allocation,
        /// and renders `<unexported ...>` in `format_repr`.
        exported: bool,
        /// Full physical field types (indexed by physical slot) for interface
        /// field operations on classes whose concrete fields are hidden.
        physical_field_tys: Vec<Ty>,
    },
    Opaque,
    Enum {
        variants: Vec<String>,
    },
    Interface {
        fields: Vec<Field>,
    },
    HostValue,
}

pub struct Field {
    pub name: String,
    pub ty: Ty,
    /// Physical 0-based field slot in the runtime `ClassObject`.
    pub slot_index: usize,
}

pub struct TypeDef {
    pub name: String,
    pub qualified_name: String,
    pub kind: TypeKind,
    pub type_params: u32,
    pub runtime: RuntimeType,
}

#[derive(Clone, Copy, Debug)]
pub enum RuntimeType {
    Class(ThinPtr<ClassObject>),
    Enum(ThinPtr<EnumObject>),
    Interface(ThinPtr<InterfaceObject>),
    None,
}

// SAFETY: class and enum objects live in static arenas for the program's life.
unsafe impl Send for RuntimeType {}
unsafe impl Sync for RuntimeType {}

pub struct Program {
    pub functions: Vec<Function>,
    pub types: Vec<TypeDef>,
    pub not_exported: Vec<NotExported>,
    by_class: HashMap<usize, TypeId>,
    by_enum: HashMap<usize, TypeId>,
    by_iface: HashMap<usize, TypeId>,
    by_name: HashMap<String, TypeId>,
    interfaces: HashMap<TypeId, ThinPtr<InterfaceObject>>,
    pub aliases: Vec<AliasDef>,
    /// Derived functions (`baml_lib_instantiate`), ids `functions.len()..`.
    /// Append-only: a function, once added, stays at its address until the
    /// program is dropped, so `function()` can hand out references to it.
    #[allow(
        clippy::vec_box,
        reason = "each function keeps its address while the list grows (`function` hands out references)"
    )]
    derived: std::sync::Mutex<Vec<Box<Function>>>,
    /// Derived ids start at `functions.len() + derived_base`: ids below
    /// that were handed out by earlier libraries of this process (before a
    /// restart) and stay unknown.
    /// True when the manifest carried explicit bridge `class_exports` entries
    /// (so unexported classes & hidden fields are redacted in `repr`).
    pub has_explicit_class_exports: bool,
    derived_base: u32,
}

// SAFETY: every pointer here targets immutable static objects of the program.
unsafe impl Send for Program {}
unsafe impl Sync for Program {}

impl Program {
    /// Builds the model from the export table and the manifest.
    ///
    /// # Safety
    /// `table` is the program's `baml_export_table`, after
    /// `baml_rt_init_static_metadata` patched its type pointers (that is,
    /// after program init ran).
    pub unsafe fn new(table: &'static ExportTable, manifest: &Manifest) -> Result<Self, String> {
        let mut b = Builder {
            root_package: manifest.root_package.clone(),
            alias_templates: manifest
                .aliases
                .iter()
                .map(|a| {
                    (
                        (a.package.clone(), a.namespace.clone(), a.name.clone()),
                        a.body.clone(),
                    )
                })
                .collect(),
            generic_fields: manifest
                .generic_classes
                .iter()
                .map(|c| {
                    (
                        (c.package.clone(), c.namespace.clone(), c.name.clone()),
                        c.fields.clone(),
                    )
                })
                .collect(),
            has_explicit_class_exports: !manifest.class_exports.is_empty(),
            class_exports: manifest
                .class_exports
                .iter()
                .map(|c| {
                    (
                        (c.package.clone(), c.namespace.clone(), c.name.clone()),
                        c.clone(),
                    )
                })
                .collect(),
            ..Builder::default()
        };
        let info = unsafe { bex2_embed::describe::describe_export_table(table) }
            .map_err(|e| format!("invalid export table: {e}"))?;
        for t in &info.types {
            if !t.ty.is_null() {
                let _ = unsafe { b.type_object(t.ty) };
            }
        }
        let mut functions = Vec::with_capacity(info.funcs.len());
        for (i, f) in info.funcs.iter().enumerate() {
            let params = &f.params;
            let facts = manifest.function(i);
            let name = facts
                .and_then(|m| m.name.clone())
                .unwrap_or_else(|| f.name.to_string());
            // The run-time types first: they register every class the
            // signature names, which a generic signature's template then
            // finds by name.
            let mut param_tys: Vec<Ty> = params
                .iter()
                .map(|p| unsafe { b.type_object(p.ty) })
                .collect();
            let mut returns = unsafe { b.type_object(f.return_ty) };
            let mut throws = unsafe { b.type_object(f.throws_ty) };
            let type_param_names = facts.map(|m| m.type_params.clone()).unwrap_or_default();
            if let Some(g) = facts.and_then(|m| m.generic.as_ref()) {
                for (slot, t) in param_tys.iter_mut().zip(&g.params) {
                    *slot = b.template_json(t);
                }
                returns = b.template_json(&g.returns);
                throws = b.template_json(&g.throws);
            }
            let method_of = facts
                .and_then(|m| m.method_of.as_deref())
                .and_then(|q| b.class_by_qualified_name(q));
            let implements = facts.and_then(|m| m.implements.as_ref());
            // A default method: its signature is over the interface's frame;
            // the export's is that frame substituted.
            let frame: Option<Vec<Ty>> = implements
                .and_then(|i| i.frame.as_ref())
                .map(|fr| fr.iter().map(|t| b.template_json(t)).collect());
            if let Some(fr) = &frame {
                for t in &mut param_tys {
                    *t = Program::substitute(t, fr);
                }
                returns = Program::substitute(&returns, fr);
                throws = Program::substitute(&throws, fr);
                // The default's `self` is typed as the interface; here it is
                // the implementing class (`Self`, the frame's first slot).
                let is_self = params.first().is_some_and(|p| p.name == "self");
                if let (true, Some(slot), Some(this)) = (is_self, param_tys.first_mut(), fr.first())
                {
                    *slot = this.clone();
                }
            }
            let implements = implements.map(|i| ImplOf {
                interface: b.template_json(&i.interface),
                args: i.args.iter().map(|t| b.template_json(t)).collect(),
                method: i.method.clone(),
                default: i.default,
            });
            let bounds: Vec<Vec<Bound>> = facts
                .and_then(|m| m.generic.as_ref())
                .map(|g| {
                    g.bounds
                        .iter()
                        .map(|slot| {
                            slot.iter()
                                .map(|bj| Bound {
                                    iface: b.template_json(&bj["iface"]),
                                    args: bj["args"]
                                        .as_array()
                                        .map(|a| a.iter().map(|t| b.template_json(t)).collect())
                                        .unwrap_or_default(),
                                    assoc: bj["assoc"]
                                        .as_array()
                                        .map(|a| {
                                            a.iter()
                                                .map(|pair| {
                                                    (
                                                        pair[0].as_str().unwrap_or("").to_string(),
                                                        b.template_json(&pair[1]),
                                                    )
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default(),
                                })
                                .collect()
                        })
                        .collect()
                })
                .unwrap_or_default();
            functions.push(Function {
                qualified_name: facts
                    .and_then(|m| m.qualified_name.clone())
                    .unwrap_or_else(|| name.clone()),
                name,
                doc: f.doc.to_string(),
                params: params
                    .iter()
                    .zip(param_tys)
                    .enumerate()
                    .map(|(idx, (p, ty))| Param {
                        name: p.name.to_string(),
                        ty,
                        has_default: p.has_default,
                        default_digest: facts
                            .and_then(|m| m.default_digests.get(idx).copied().flatten()),
                    })
                    .collect(),
                returns,
                throws,
                may_wait: facts.is_none_or(|m| m.may_wait),
                method_of,
                type_params: type_param_names.len() as u32,
                type_param_names,
                trampoline: f.trampoline,
                instance_of: None,
                bounds,
                implements,
                frame,
                virtual_method: None,
            });
        }
        b.finish_pending();
        // Hydrate interface fields and virtual interface methods (`<dyn Iface>.method`)
        // for every interface registered in `b.types`.
        let iface_defs: HashMap<(String, String, String), &crate::manifest::InterfaceDef> =
            manifest
                .interfaces
                .iter()
                .map(|id| {
                    (
                        (id.package.clone(), id.namespace.clone(), id.name.clone()),
                        id,
                    )
                })
                .collect();
        let registered_ifaces: Vec<(TypeId, ThinPtr<InterfaceObject>)> =
            b.interfaces.iter().map(|(&tid, &ptr)| (tid, ptr)).collect();
        let mut sorted_ifaces = registered_ifaces;
        sorted_ifaces.sort_by_key(|(tid, _)| *tid);
        for (tid, iface_ptr) in sorted_ifaces {
            let iface_ref = unsafe { iface_ptr.as_ref() };
            let pkg_name = unsafe { iface_ref.package().as_ref() }
                .claimed_name
                .to_string();
            let ns_name = iface_ref
                .namespace_path()
                .as_deref()
                .map(str::to_string)
                .unwrap_or_default();
            let name = iface_ref.name().to_string();
            let Some(idef) = iface_defs.get(&(pkg_name, ns_name, name)).copied() else {
                continue;
            };
            let fields: Vec<Field> = idef
                .fields
                .iter()
                .enumerate()
                .map(|(i, f)| Field {
                    name: f.name.clone(),
                    ty: b.template_json(&f.ty),
                    slot_index: i,
                })
                .collect();
            b.types[tid as usize].kind = TypeKind::Interface { fields };
            let iface_qn = b.types[tid as usize].qualified_name.clone();
            for m in &idef.methods {
                let params: Vec<Param> = m
                    .params
                    .iter()
                    .map(|p| Param {
                        name: p.name.clone(),
                        ty: b.template_json(&p.ty),
                        has_default: p.has_default,
                        default_digest: None,
                    })
                    .collect();
                let returns = b.template_json(&m.returns);
                let throws = b.template_json(&m.throws);
                let vname = format!("<dyn {iface_qn}>.{}", m.name);
                functions.push(Function {
                    qualified_name: vname.clone(),
                    name: vname,
                    doc: String::new(),
                    params,
                    returns,
                    throws,
                    may_wait: m.may_wait,
                    method_of: Some(tid),
                    type_params: m.type_params.len() as u32,
                    type_param_names: m.type_params.clone(),
                    trampoline: virtual_method_sentinel_trampoline,
                    instance_of: None,
                    bounds: Vec::new(),
                    implements: None,
                    frame: None,
                    virtual_method: Some(VirtualMethod {
                        iface_id: tid,
                        method: m.name.clone(),
                        method_idx: m.idx,
                        iface_arity: m.iface_arity,
                    }),
                });
            }
        }
        b.finish_pending();
        // Every alias met, unrolled once on its own (what an `AliasRef`
        // stands for); a body can name classes and aliases not met yet.
        let mut bodies: Vec<Ty> = Vec::new();
        while bodies.len() < b.alias_keys.len() {
            let i = bodies.len();
            let key = b.alias_keys[i].clone();
            b.alias_stack = vec![i as u32];
            let body = match b.alias_objs.get(&key).copied() {
                Some(obj) => unsafe { b.realized(&obj.as_ref().definition) },
                None => {
                    let tpl = b.alias_templates.get(&key).cloned().unwrap_or(Json::Null);
                    b.template_json(&tpl)
                }
            };
            b.alias_stack.clear();
            bodies.push(body);
            b.finish_pending();
        }
        let aliases = b
            .alias_keys
            .iter()
            .zip(bodies)
            .map(|(key, body)| AliasDef {
                qualified_name: b.qualified_alias_name(&key.0, &key.1, &key.2),
                body,
                runtime: b.alias_objs.get(key).copied(),
            })
            .collect();
        let by_name = b
            .types
            .iter()
            .enumerate()
            .map(|(i, t)| (t.qualified_name.clone(), i as TypeId))
            .collect();
        Ok(Self {
            functions,
            types: b.types,
            not_exported: manifest.not_exported.clone(),
            by_class: b.by_class,
            by_enum: b.by_enum,
            by_iface: b.by_iface,
            by_name,
            interfaces: b.interfaces,
            aliases,
            derived: std::sync::Mutex::new(Vec::new()),
            has_explicit_class_exports: !manifest.class_exports.is_empty(),
            derived_base: 0,
        })
    }

    pub fn alias_body(&self, i: u32) -> &Ty {
        self.aliases
            .get(i as usize)
            .map_or(&Ty::Unknown, |a| &a.body)
    }

    /// The recursive alias with this qualified name (`baml.json.json`), or
    /// with this short name when exactly one alias has it (`json`).
    pub fn alias_named(&self, name: &str) -> Option<u32> {
        if let Some(i) = self.aliases.iter().position(|a| a.qualified_name == name) {
            return u32::try_from(i).ok();
        }
        let mut short = self
            .aliases
            .iter()
            .enumerate()
            .filter(|(_, a)| a.qualified_name.rsplit('.').next() == Some(name));
        match (short.next(), short.next()) {
            (Some((i, _)), None) => u32::try_from(i).ok(),
            _ => None,
        }
    }

    pub fn alias_name(&self, i: u32) -> &str {
        self.aliases
            .get(i as usize)
            .map_or("a recursive alias", |a| a.qualified_name.as_str())
    }

    pub fn function(&self, id: FuncId) -> Option<&Function> {
        if let Some(f) = self.functions.get(id as usize) {
            return Some(f);
        }
        let i = (id as usize)
            .checked_sub(self.functions.len())?
            .checked_sub(self.derived_base as usize)?;
        let derived = self
            .derived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let f: *const Function = &raw const **derived.get(i)?;
        // SAFETY: derived functions are boxed and never removed or moved
        // before the program is dropped (see `derived`).
        Some(unsafe { &*f })
    }

    pub fn add_derived(&self, f: Function) -> FuncId {
        let mut derived = self
            .derived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        derived.push(Box::new(f));
        (self.functions.len() + self.derived_base as usize + derived.len() - 1) as FuncId
    }

    /// Derived ids of this program start after `base` ids handed out before
    /// (set once, before the program is shared).
    pub fn set_derived_base(&mut self, base: u32) {
        self.derived_base = base;
    }

    pub fn is_stale_derived(&self, id: FuncId) -> bool {
        (id as usize)
            .checked_sub(self.functions.len())
            .is_some_and(|i| i < self.derived_base as usize)
    }

    pub fn derived_count(&self) -> usize {
        self.derived
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// The canonical order of a union's flat `members` (README, "Union
    /// member numbers"): for each canonical position, the index of that
    /// member in `members` (the order written). Member numbers on the wire
    /// and in `describe` are canonical positions; matching a value to a
    /// member still follows the order written.
    pub fn canonical_order(&self, members: &[Ty]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..members.len()).collect();
        order.sort_by(|&a, &b| self.cmp_canonical(&members[a], &members[b]));
        order
    }

    /// The structural, total order of union members (README, "Union member
    /// numbers"), on the types as `describe` writes them: a recursive alias
    /// is its body, its self-reference `unknown`; a type parameter or a
    /// projection is `erased`.
    #[allow(clippy::many_single_char_names)]
    pub fn cmp_canonical(&self, a: &Ty, b: &Ty) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        fn kind(t: &Ty) -> u8 {
            match t {
                Ty::Null => 0,
                Ty::Bool => 1,
                Ty::Int => 2,
                Ty::Float => 3,
                Ty::String => 4,
                Ty::Bytes => 5,
                Ty::Bigint => 6,
                Ty::Literal(_) => 7,
                Ty::Enum(_) | Ty::EnumVariant(..) => 8,
                Ty::Class(_) | Ty::Opaque(_) | Ty::Generic(..) => 9,
                Ty::Interface(..) => 10,
                Ty::HostValue => 11,
                Ty::List(_) => 12,
                Ty::Map(..) => 13,
                Ty::Tuple(_) => 14,
                Ty::Optional(_) => 15,
                Ty::Union(_) => 16,
                Ty::Function(_) => 17,
                Ty::Future(..) => 18,
                Ty::Unknown | Ty::AliasRef(_) => 19,
                Ty::Never => 20,
                Ty::Type => 21,
                Ty::Erased | Ty::TypeParam(_) | Ty::Projection(..) => 22,
                Ty::Alias(_, body) => kind(body),
            }
        }
        fn lit_kind(l: &Lit) -> u8 {
            match l {
                Lit::Bool(_) => 0,
                Lit::Int(_) => 1,
                Lit::Float(_) => 2,
                Lit::String(_) => 3,
                Lit::Bigint(_) => 4,
            }
        }
        fn cmp_decimal(a: &str, b: &str) -> Ordering {
            let (na, da) = a.strip_prefix('-').map_or((false, a), |d| (true, d));
            let (nb, db) = b.strip_prefix('-').map_or((false, b), |d| (true, d));
            let da = da.trim_start_matches('0');
            let db = db.trim_start_matches('0');
            let zero = |d: &str| d.is_empty();
            let (na, nb) = (na && !zero(da), nb && !zero(db));
            let mag = da.len().cmp(&db.len()).then_with(|| da.cmp(db));
            match (na, nb) {
                (false, false) => mag,
                (true, true) => mag.reverse(),
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
            }
        }
        fn all(p: &Program, a: &[Ty], b: &[Ty]) -> Ordering {
            a.len().cmp(&b.len()).then_with(|| {
                a.iter()
                    .zip(b)
                    .map(|(x, y)| p.cmp_canonical(x, y))
                    .find(|o| o.is_ne())
                    .unwrap_or(Ordering::Equal)
            })
        }
        let name = |id: TypeId| self.type_def(id).qualified_name.as_bytes();
        match (a, b) {
            (Ty::Alias(_, x), _) => return self.cmp_canonical(x, b),
            (_, Ty::Alias(_, y)) => return self.cmp_canonical(a, y),
            _ => {}
        }
        let by_kind = kind(a).cmp(&kind(b));
        if by_kind.is_ne() {
            return by_kind;
        }
        match (a, b) {
            (Ty::Literal(x), Ty::Literal(y)) => {
                lit_kind(x).cmp(&lit_kind(y)).then_with(|| match (x, y) {
                    (Lit::Bool(x), Lit::Bool(y)) => x.cmp(y),
                    (Lit::Int(x), Lit::Int(y)) => x.cmp(y),
                    (Lit::Float(x), Lit::Float(y)) => {
                        let f = |s: &str| s.parse::<f64>().unwrap_or(f64::NAN);
                        f(x).total_cmp(&f(y))
                    }
                    (Lit::String(x), Lit::String(y)) => x.as_bytes().cmp(y.as_bytes()),
                    (Lit::Bigint(x), Lit::Bigint(y)) => cmp_decimal(x, y),
                    _ => Ordering::Equal,
                })
            }
            (Ty::Enum(x) | Ty::EnumVariant(x, _), Ty::Enum(y) | Ty::EnumVariant(y, _)) => {
                let variant = |t: &Ty| match t {
                    Ty::EnumVariant(_, v) => Some(*v),
                    _ => None,
                };
                name(*x)
                    .cmp(name(*y))
                    .then_with(|| variant(a).cmp(&variant(b)))
            }
            (
                Ty::Class(x) | Ty::Opaque(x) | Ty::Generic(x, _),
                Ty::Class(y) | Ty::Opaque(y) | Ty::Generic(y, _),
            ) => {
                fn args(t: &Ty) -> &[Ty] {
                    match t {
                        Ty::Generic(_, args) => args,
                        _ => &[],
                    }
                }
                name(*x)
                    .cmp(name(*y))
                    .then_with(|| all(self, args(a), args(b)))
            }
            (Ty::Interface(x, xa, xassoc), Ty::Interface(y, ya, yassoc)) => name(*x)
                .cmp(name(*y))
                .then_with(|| all(self, xa, ya))
                .then_with(|| {
                    xassoc.len().cmp(&yassoc.len()).then_with(|| {
                        let mut xs: Vec<(&str, &Ty)> =
                            xassoc.iter().map(|(k, v)| (k.as_str(), v)).collect();
                        let mut ys: Vec<(&str, &Ty)> =
                            yassoc.iter().map(|(k, v)| (k.as_str(), v)).collect();
                        xs.sort_by_key(|(k, _)| *k);
                        ys.sort_by_key(|(k, _)| *k);
                        xs.iter()
                            .zip(&ys)
                            .map(|((xk, xv), (yk, yv))| {
                                xk.cmp(yk).then_with(|| self.cmp_canonical(xv, yv))
                            })
                            .find(|o| o.is_ne())
                            .unwrap_or(Ordering::Equal)
                    })
                }),
            (Ty::List(x), Ty::List(y)) | (Ty::Optional(x), Ty::Optional(y)) => {
                self.cmp_canonical(x, y)
            }
            (Ty::Map(ka, va), Ty::Map(kb, vb)) | (Ty::Future(ka, va), Ty::Future(kb, vb)) => self
                .cmp_canonical(ka, kb)
                .then_with(|| self.cmp_canonical(va, vb)),
            (Ty::Tuple(x), Ty::Tuple(y)) => all(self, x, y),
            (Ty::Union(x), Ty::Union(y)) => {
                let sorted = |ms: &[Ty]| -> Vec<Ty> {
                    self.canonical_order(ms)
                        .into_iter()
                        .map(|i| ms[i].clone())
                        .collect()
                };
                all(self, &sorted(x), &sorted(y))
            }
            (Ty::Function(x), Ty::Function(y)) => all(self, &x.params, &y.params)
                .then_with(|| self.cmp_canonical(&x.ret, &y.ret))
                .then_with(|| self.cmp_canonical(&x.throws, &y.throws)),
            (Ty::TypeParam(x), Ty::TypeParam(y)) => x.cmp(y),
            (Ty::TypeParam(_), _) => Ordering::Greater,
            (_, Ty::TypeParam(_)) => Ordering::Less,
            _ => Ordering::Equal,
        }
    }

    pub fn type_def(&self, id: TypeId) -> &TypeDef {
        &self.types[id as usize]
    }

    pub fn class_id(&self, class: ThinPtr<ClassObject>) -> Option<TypeId> {
        self.by_class
            .get(&(class.addr().as_ptr() as usize))
            .copied()
    }

    pub fn enum_id(&self, en: ThinPtr<EnumObject>) -> Option<TypeId> {
        self.by_enum.get(&(en.addr().as_ptr() as usize)).copied()
    }

    pub fn type_named(&self, qualified_name: &str) -> Option<TypeId> {
        self.by_name.get(qualified_name).copied()
    }

    pub fn fields(&self, id: TypeId) -> &[Field] {
        match &self.type_def(id).kind {
            TypeKind::Class { fields, .. } => fields,
            _ => &[],
        }
    }

    pub fn substitute(ty: &Ty, args: &[Ty]) -> Ty {
        let s = |t: &Ty| Self::substitute(t, args);
        match ty {
            Ty::TypeParam(i) => args.get(*i as usize).cloned().unwrap_or_else(|| ty.clone()),
            Ty::List(t) => Ty::List(Box::new(s(t))),
            Ty::Map(k, v) => Ty::Map(Box::new(s(k)), Box::new(s(v))),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(s).collect()),
            Ty::Optional(t) => flatten(vec![Ty::Null, s(t)]),
            Ty::Union(ts) => flatten(ts.iter().map(s).collect()),
            Ty::Generic(id, ts) => Ty::Generic(*id, ts.iter().map(s).collect()),
            Ty::Interface(id, args, assoc) => Ty::Interface(
                *id,
                args.iter().map(s).collect(),
                assoc.iter().map(|(k, v)| (k.clone(), s(v))).collect(),
            ),
            Ty::Function(f) => Ty::Function(Box::new(FnTy {
                params: f.params.iter().map(s).collect(),
                param_layout: f.param_layout.clone(),
                ret: s(&f.ret),
                throws: s(&f.throws),
            })),
            Ty::Future(v, e) => Ty::Future(Box::new(s(v)), Box::new(s(e))),
            Ty::Projection(base, p) => {
                let base = s(base);
                match p.resolve(&base) {
                    Some(binding) => binding,
                    None => Ty::Projection(Box::new(base), p.clone()),
                }
            }
            other => other.clone(),
        }
    }

    /// Reads a type in its `describe` form (what `describe` writes for a
    /// parameter, a field, ...): the form a host would name a type argument
    /// in. Classes and enums by `"id"` (a listed type) or by
    /// `"qualified_name"`. A recursive alias by name, `{"kind": "alias",
    /// "qualified_name": "baml.json.json"}` (input only: `describe` writes
    /// an alias unrolled once): its values are checked against the alias at
    /// every depth.
    pub fn ty_from_describe(&self, j: &Json) -> Result<Ty, String> {
        let kind = j.get("kind").and_then(Json::as_str).unwrap_or("");
        let sub = |key: &str| -> Result<Ty, String> {
            self.ty_from_describe(j.get(key).ok_or_else(|| format!("{kind}: no `{key}`"))?)
        };
        let list = |key: &str| -> Result<Vec<Ty>, String> {
            j.get(key)
                .and_then(Json::as_array)
                .ok_or_else(|| format!("{kind}: no `{key}`"))?
                .iter()
                .map(|t| self.ty_from_describe(t))
                .collect()
        };
        let named = || -> Result<TypeId, String> {
            if let Some(id) = j.get("id").and_then(Json::as_u64) {
                return u32::try_from(id)
                    .ok()
                    .filter(|&id| (id as usize) < self.types.len())
                    .ok_or_else(|| format!("unknown type id {id}"));
            }
            let q = j
                .get("qualified_name")
                .or_else(|| j.get("name"))
                .and_then(Json::as_str)
                .unwrap_or("");
            self.type_named(q)
                .ok_or_else(|| format!("unknown type `{q}`"))
        };
        Ok(match kind {
            "null" => Ty::Null,
            "bool" => Ty::Bool,
            "int" => Ty::Int,
            "float" => Ty::Float,
            "string" => Ty::String,
            "bytes" | "uint8array" => Ty::Bytes,
            "bigint" => Ty::Bigint,
            "unknown" => Ty::Unknown,
            "never" => Ty::Never,
            "host_value" => Ty::HostValue,
            "type" => Ty::Type,
            "literal" => {
                let v = j.get("value").ok_or("literal: no `value`")?;
                Ty::Literal(match v {
                    Json::String(s) if j.get("bigint").and_then(Json::as_bool) == Some(true) => {
                        Lit::Bigint(s.clone())
                    }
                    Json::String(s) => Lit::String(s.as_str().into()),
                    Json::Bool(b) => Lit::Bool(*b),
                    Json::Number(n) => match n.as_i64() {
                        Some(i) => Lit::Int(i),
                        None => Lit::Float(n.to_string()),
                    },
                    _ => return Err("literal: bad `value`".to_string()),
                })
            }
            "list" => Ty::List(Box::new(sub("of")?)),
            "map" => Ty::Map(Box::new(sub("key")?), Box::new(sub("value")?)),
            "tuple" => Ty::Tuple(list("items")?),
            "optional" => flatten(vec![Ty::Null, sub("of")?]),
            "union" => flatten(list("members")?),
            "alias" => {
                let q = j
                    .get("qualified_name")
                    .or_else(|| j.get("name"))
                    .and_then(Json::as_str)
                    .unwrap_or("");
                let i = self
                    .alias_named(q)
                    .ok_or_else(|| format!("unknown recursive alias `{q}`"))?;
                Ty::Alias(i, Box::new(self.alias_body(i).clone()))
            }
            "class" | "enum" | "interface" | "opaque" => {
                let id = named()?;
                let args = match j.get("args") {
                    Some(_) => list("args")?,
                    None => Vec::new(),
                };
                let assoc = match j.get("associated_types") {
                    Some(v) => {
                        v.as_array()
                            .ok_or("interface: `associated_types` must be an array")?
                            .iter()
                            .map(|pair| {
                                let arr = pair.as_array().filter(|a| a.len() == 2).ok_or(
                                    "interface: associated_types entry must be [name, ty]",
                                )?;
                                let name = arr[0]
                                    .as_str()
                                    .ok_or("interface: associated_types name must be a string")?
                                    .to_string();
                                let ty = self.ty_from_describe(&arr[1])?;
                                Ok::<(String, Ty), String>((name, ty))
                            })
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    None => Vec::new(),
                };
                self.ty_of_def(id, args, assoc, j.get("variant").and_then(Json::as_u64))
            }
            "function" => {
                let sig = j.get("signature").unwrap_or(j);
                let f = FnTy {
                    params: sig
                        .get("params")
                        .and_then(Json::as_array)
                        .ok_or("function: no `params`")?
                        .iter()
                        .map(|t| self.ty_from_describe(t))
                        .collect::<Result<_, _>>()?,
                    param_layout: Vec::new(),
                    ret: self
                        .ty_from_describe(sig.get("returns").ok_or("function: no `returns`")?)?,
                    throws: match sig.get("throws") {
                        Some(t) => self.ty_from_describe(t)?,
                        None => Ty::Unknown,
                    },
                };
                Ty::Function(Box::new(f))
            }
            "future" => Ty::Future(
                Box::new(sub("of")?),
                Box::new(match j.get("throws") {
                    Some(t) => self.ty_from_describe(t)?,
                    None => Ty::Unknown,
                }),
            ),
            other => return Err(format!("cannot build a type of kind `{other}`")),
        })
    }

    fn ty_of_def(
        &self,
        id: TypeId,
        args: Vec<Ty>,
        assoc: Vec<(String, Ty)>,
        variant: Option<u64>,
    ) -> Ty {
        let def = self.type_def(id);
        match &def.kind {
            TypeKind::Opaque => Ty::Opaque(id),
            TypeKind::HostValue => Ty::HostValue,
            TypeKind::Interface { .. } => Ty::Interface(id, args, assoc),
            TypeKind::Enum { .. } => match variant {
                Some(v) => Ty::EnumVariant(id, v as u32),
                None => Ty::Enum(id),
            },
            TypeKind::Class { .. } if def.type_params > 0 => {
                Ty::Generic(id, pad(args, def.type_params))
            }
            TypeKind::Class { .. } => Ty::Class(id),
        }
    }

    /// The run-time form of a concrete type, for a `TypeObject` (a type
    /// argument of a generic call: allocate it with
    /// `OSWorker::alloc_type(None, ..)`). `None` when `ty` is not concrete
    /// (a type parameter, an erased type) or names something the program
    /// has no run-time object for.
    pub fn realized(&self, ty: &Ty) -> Option<RealizedTy<TypeHead>> {
        let r = |t: &Ty| self.realized(t);
        Some(match ty {
            Ty::Alias(i, body) => match self.alias_head(*i) {
                Some(head) => RealizedTy::TypeAlias(head),
                None => return self.realized(body),
            },
            Ty::AliasRef(i) => self
                .alias_head(*i)
                .map_or(RealizedTy::Unknown, RealizedTy::TypeAlias),
            Ty::Null => RealizedTy::Null,
            Ty::Bool => RealizedTy::Bool,
            Ty::Int => RealizedTy::Int,
            Ty::Float => RealizedTy::Float,
            Ty::String => RealizedTy::String,
            Ty::Bytes => RealizedTy::Uint8Array,
            Ty::Bigint => RealizedTy::Bigint,
            Ty::Unknown => RealizedTy::Unknown,
            Ty::Never => RealizedTy::Never,
            Ty::Type => RealizedTy::Type,
            Ty::Literal(l) => RealizedTy::Literal(
                match l {
                    Lit::Int(i) => Literal::Int(*i),
                    Lit::Bigint(d) => Literal::Bigint(d.parse().ok()?),
                    Lit::Float(f) => Literal::Float(f.clone()),
                    Lit::String(s) => Literal::String(s.to_string()),
                    Lit::Bool(b) => Literal::Bool(*b),
                },
                baml_type::Freshness::Regular,
            ),
            Ty::Class(id) | Ty::Opaque(id) => {
                RealizedTy::Class(self.class_head(*id)?, Box::new([]))
            }
            Ty::HostValue => RealizedTy::Class(
                self.class_head(self.type_named(HOST_VALUE_CLASS)?)?,
                Box::new([]),
            ),
            Ty::Generic(id, args) => RealizedTy::Class(
                self.class_head(*id)?,
                args.iter().map(r).collect::<Option<_>>()?,
            ),
            Ty::Enum(id) => RealizedTy::Enum(self.enum_head(*id)?),
            Ty::EnumVariant(id, v) => {
                let TypeKind::Enum { variants } = &self.type_def(*id).kind else {
                    return None;
                };
                RealizedTy::EnumVariant(
                    self.enum_head(*id)?,
                    baml_type::Name::new(variants.get(*v as usize)?),
                )
            }
            Ty::Interface(id, args, assoc) => {
                let iface = *self.interfaces.get(id)?;
                let r_args: Box<[RealizedTy<TypeHead>]> =
                    args.iter().map(r).collect::<Option<_>>()?;
                let r_assoc: Box<[(baml_type::Name, RealizedTy<TypeHead>)]> = assoc
                    .iter()
                    .map(|(k, v)| Some((baml_type::Name::new(k), r(v)?)))
                    .collect::<Option<_>>()?;
                RealizedTy::Interface(
                    unsafe { TypeHead::new(*iface.as_ref().type_tag(), iface.cast::<Object>()) },
                    r_args,
                    r_assoc,
                )
            }
            Ty::List(t) => RealizedTy::List(Box::new(r(t)?)),
            Ty::Map(k, v) => RealizedTy::Map {
                key: Box::new(r(k)?),
                value: Box::new(r(v)?),
            },
            Ty::Tuple(ts) => RealizedTy::Tuple(ts.iter().map(r).collect::<Option<_>>()?),
            Ty::Optional(t) => RealizedTy::optional(r(t)?),
            Ty::Union(ts) => RealizedTy::Union(ts.iter().map(r).collect::<Option<_>>()?),
            Ty::Function(f) => RealizedTy::Function {
                params: f
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let ty = r(p)?;
                        let param = match f.param_layout.get(i).and_then(Option::as_deref) {
                            Some(name) => RealizedFunctionParamTy::optional(
                                (!name.is_empty()).then(|| baml_type::Name::new(name)),
                                ty,
                            ),
                            None => RealizedFunctionParamTy::required(None, ty),
                        };
                        Some(param)
                    })
                    .collect::<Option<_>>()?,
                ret: Box::new(r(&f.ret)?),
                throws: Box::new(r(&f.throws)?),
            },
            Ty::Future(v, e) => RealizedTy::Future(Box::new(r(v)?), Box::new(r(e)?)),
            Ty::Erased | Ty::Projection(..) | Ty::TypeParam(_) => return None,
        })
    }

    /// The declared form of a run-time type (a `reflect.Type` value's
    /// `TypeObject.ty`), to describe it to a host: the inverse of
    /// [`Self::realized`]. A recursive alias stays [`Ty::Alias`] (it is
    /// described by name). Refused, with the reason, for what a description
    /// cannot say: a class, enum, interface or alias the export table does
    /// not list, an interface with type arguments or associated types, a
    /// type variable or a projection.
    pub fn ty_of_type_value(&self, r: &RealizedTy<TypeHead>) -> Result<Ty, String> {
        let rec = |x: &RealizedTy<TypeHead>| self.ty_of_type_value(x);
        let decl = |head: &TypeHead| head.declaration().addr().as_ptr() as usize;
        let unlisted =
            |head: &TypeHead| format!("`{}` is not in the export table", head_name(head));
        Ok(match r {
            RealizedTy::Null => Ty::Null,
            RealizedTy::Bool => Ty::Bool,
            RealizedTy::Int => Ty::Int,
            RealizedTy::Float => Ty::Float,
            RealizedTy::String => Ty::String,
            RealizedTy::Uint8Array => Ty::Bytes,
            RealizedTy::Bigint => Ty::Bigint,
            RealizedTy::Unknown => Ty::Unknown,
            RealizedTy::Never => Ty::Never,
            RealizedTy::Type => Ty::Type,
            RealizedTy::Literal(lit, _) => Ty::Literal(lit_of(lit)),
            RealizedTy::Class(head, args) => {
                let id = self
                    .by_class
                    .get(&decl(head))
                    .copied()
                    .ok_or_else(|| unlisted(head))?;
                let args = args.iter().map(rec).collect::<Result<Vec<_>, _>>()?;
                self.ty_of_def(id, args, Vec::new(), None)
            }
            RealizedTy::Enum(head) => Ty::Enum(
                self.by_enum
                    .get(&decl(head))
                    .copied()
                    .ok_or_else(|| unlisted(head))?,
            ),
            RealizedTy::EnumVariant(head, variant) => {
                let id = self
                    .by_enum
                    .get(&decl(head))
                    .copied()
                    .ok_or_else(|| unlisted(head))?;
                let TypeKind::Enum { variants } = &self.type_def(id).kind else {
                    return Err(unlisted(head));
                };
                let i = variants
                    .iter()
                    .position(|v| v == variant.as_str())
                    .ok_or_else(|| format!("enum variant `{}` not found", variant.as_str()))?;
                Ty::EnumVariant(id, i as u32)
            }
            RealizedTy::Interface(head, args, assoc) => {
                let id = self
                    .interfaces
                    .iter()
                    .find(|(_, obj)| obj.addr().as_ptr() as usize == decl(head))
                    .map(|(id, _)| *id)
                    .ok_or_else(|| unlisted(head))?;
                let args = args.iter().map(rec).collect::<Result<Vec<_>, _>>()?;
                let assoc = assoc
                    .iter()
                    .map(|(k, v)| Ok((k.to_string(), rec(v)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                Ty::Interface(id, args, assoc)
            }
            RealizedTy::TypeAlias(head) => {
                let i = self
                    .aliases
                    .iter()
                    .position(|a| {
                        a.runtime
                            .is_some_and(|o| o.addr().as_ptr() as usize == decl(head))
                    })
                    .ok_or_else(|| unlisted(head))?;
                Ty::Alias(i as u32, Box::new(self.alias_body(i as u32).clone()))
            }
            RealizedTy::List(e) => Ty::List(Box::new(rec(e)?)),
            RealizedTy::Map { key, value } => Ty::Map(Box::new(rec(key)?), Box::new(rec(value)?)),
            RealizedTy::Tuple(ts) => Ty::Tuple(ts.iter().map(rec).collect::<Result<_, _>>()?),
            RealizedTy::Union(ms) => flatten(ms.iter().map(rec).collect::<Result<_, _>>()?),
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => {
                let param_layout = if params
                    .iter()
                    .any(|p| p.mode == baml_type::FunctionParamMode::Optional)
                {
                    params
                        .iter()
                        .map(|p| {
                            if p.mode == baml_type::FunctionParamMode::Optional {
                                Some(p.name.as_deref().unwrap_or("").to_string())
                            } else {
                                None
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Ty::Function(Box::new(FnTy {
                    params: params
                        .iter()
                        .map(|p| rec(&p.ty))
                        .collect::<Result<_, _>>()?,
                    param_layout,
                    ret: rec(ret)?,
                    throws: rec(throws)?,
                }))
            }
            RealizedTy::Future(v, e) => Ty::Future(Box::new(rec(v)?), Box::new(rec(e)?)),
            other => {
                return Err(format!(
                    "`{other}` (a type variable, a projection or a media type) cannot be \
                     described"
                ));
            }
        })
    }

    /// Converts a runtime field `TyTemplate<TypeHead>` into a boundary `Ty`,
    /// substituting `TyTemplate::TypeArgRef(i)` from `targs`. Used when an
    /// unexported concrete class is accessed through an exported generic
    /// interface.
    pub fn ty_of_template_with_args(
        &self,
        t: &TyTemplate<TypeHead>,
        targs: &[Ty],
    ) -> Result<Ty, String> {
        let rec = |sub: &TyTemplate<TypeHead>| self.ty_of_template_with_args(sub, targs);
        let decl = |head: &TypeHead| head.declaration().addr().as_ptr() as usize;
        let unlisted =
            |head: &TypeHead| format!("`{}` is not in the export table", head_name(head));
        Ok(match t {
            TyTemplate::Null => Ty::Null,
            TyTemplate::Bool => Ty::Bool,
            TyTemplate::Int => Ty::Int,
            TyTemplate::Float => Ty::Float,
            TyTemplate::String => Ty::String,
            TyTemplate::Uint8Array => Ty::Bytes,
            TyTemplate::Bigint => Ty::Bigint,
            TyTemplate::Unknown => Ty::Unknown,
            TyTemplate::Never => Ty::Never,
            TyTemplate::Type => Ty::Type,
            TyTemplate::Literal(lit, _) => Ty::Literal(lit_of(lit)),
            TyTemplate::TypeArgRef(i) => {
                targs.get(*i as usize).cloned().unwrap_or(Ty::TypeParam(*i))
            }
            TyTemplate::Class(head, args) => {
                let id = self
                    .by_class
                    .get(&decl(head))
                    .copied()
                    .ok_or_else(|| unlisted(head))?;
                let args = args.iter().map(rec).collect::<Result<Vec<_>, _>>()?;
                self.ty_of_def(id, args, Vec::new(), None)
            }
            TyTemplate::Enum(head) => Ty::Enum(
                self.by_enum
                    .get(&decl(head))
                    .copied()
                    .ok_or_else(|| unlisted(head))?,
            ),
            TyTemplate::EnumVariant(head, variant) => {
                let id = self
                    .by_enum
                    .get(&decl(head))
                    .copied()
                    .ok_or_else(|| unlisted(head))?;
                let TypeKind::Enum { variants } = &self.type_def(id).kind else {
                    return Err(unlisted(head));
                };
                let i = variants
                    .iter()
                    .position(|v| v == variant.as_str())
                    .ok_or_else(|| format!("enum variant `{}` not found", variant.as_str()))?;
                Ty::EnumVariant(id, i as u32)
            }
            TyTemplate::Interface(head, args, assoc) => {
                let id = self
                    .interfaces
                    .iter()
                    .find(|(_, obj)| obj.addr().as_ptr() as usize == decl(head))
                    .map(|(id, _)| *id)
                    .ok_or_else(|| unlisted(head))?;
                let args = args.iter().map(rec).collect::<Result<Vec<_>, _>>()?;
                let assoc = assoc
                    .iter()
                    .map(|(k, v)| Ok((k.to_string(), rec(v)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                Ty::Interface(id, args, assoc)
            }
            TyTemplate::TypeAlias(head) => {
                let i = self
                    .aliases
                    .iter()
                    .position(|a| {
                        a.runtime
                            .is_some_and(|o| o.addr().as_ptr() as usize == decl(head))
                    })
                    .ok_or_else(|| unlisted(head))?;
                Ty::Alias(i as u32, Box::new(self.alias_body(i as u32).clone()))
            }
            TyTemplate::List(e) => Ty::List(Box::new(rec(e)?)),
            TyTemplate::Map { key, value } => Ty::Map(Box::new(rec(key)?), Box::new(rec(value)?)),
            TyTemplate::Tuple(ts) => Ty::Tuple(ts.iter().map(rec).collect::<Result<_, _>>()?),
            TyTemplate::Union(ms) => flatten(ms.iter().map(rec).collect::<Result<_, _>>()?),
            TyTemplate::Function {
                params,
                ret,
                throws,
            } => {
                let param_layout = if params
                    .iter()
                    .any(|p| p.mode == baml_type::FunctionParamMode::Optional)
                {
                    params
                        .iter()
                        .map(|p| {
                            if p.mode == baml_type::FunctionParamMode::Optional {
                                Some(p.name.as_deref().unwrap_or("").to_string())
                            } else {
                                None
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Ty::Function(Box::new(FnTy {
                    params: params
                        .iter()
                        .map(|p| rec(&p.ty))
                        .collect::<Result<_, _>>()?,
                    param_layout,
                    ret: rec(ret)?,
                    throws: rec(throws)?,
                }))
            }
            TyTemplate::Future(v, e) => Ty::Future(Box::new(rec(v)?), Box::new(rec(e)?)),
            TyTemplate::Resource
            | TyTemplate::PromptAst
            | TyTemplate::AssociatedTypeProjection { .. } => {
                return Err("template cannot be described at the boundary".to_string());
            }
        })
    }

    fn class_head(&self, id: TypeId) -> Option<TypeHead> {
        let RuntimeType::Class(c) = self.type_def(id).runtime else {
            return None;
        };
        Some(unsafe { TypeHead::new(*c.as_ref().type_tag(), c.cast::<Object>()) })
    }

    fn enum_head(&self, id: TypeId) -> Option<TypeHead> {
        let RuntimeType::Enum(e) = self.type_def(id).runtime else {
            return None;
        };
        Some(unsafe { TypeHead::new(*e.as_ref().type_tag(), e.cast::<Object>()) })
    }

    fn alias_head(&self, i: u32) -> Option<TypeHead> {
        let obj = self.aliases.get(i as usize)?.runtime?;
        Some(unsafe { TypeHead::new(obj.as_ref().type_tag, obj.cast::<Object>()) })
    }

    /// Lowers a runtime [`TypeHead`] into a wire-serializable [`baml_type::realized_wire::WireHead`].
    pub fn wire_head(&self, head: &TypeHead) -> baml_type::realized_wire::WireHead {
        let decl = head.declaration();
        let ptr = decl.addr().as_ptr() as usize;
        let describe_type_id = match layout_of(decl) {
            ObjectLayout::Class => self.by_class.get(&ptr).copied(),
            ObjectLayout::Enum => self.by_enum.get(&ptr).copied(),
            ObjectLayout::Interface => self.by_iface.get(&ptr).copied(),
            _ => None,
        };
        let qualified_name = match describe_type_id {
            Some(id) => self.types[id as usize].qualified_name.clone(),
            None => baml_type::HeadDisplay::head_display_name(head),
        };
        baml_type::realized_wire::WireHead::new(
            head.type_tag().raw(),
            describe_type_id,
            qualified_name,
        )
    }
}

fn pad(mut args: Vec<Ty>, n: u32) -> Vec<Ty> {
    args.resize(n as usize, Ty::Erased);
    args
}

/// Reads a `(ptr, len)` UTF-8 slice of the static tables.
///
/// # Safety
/// `ptr` points to `len` bytes of static, valid UTF-8 (or is null).
pub unsafe fn raw_str(ptr: *const u8, len: usize) -> &'static str {
    if ptr.is_null() || len == 0 {
        return "";
    }
    unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr, len)) }
}

#[derive(Default)]
struct Builder {
    root_package: Option<String>,
    generic_fields: HashMap<(String, String, String), Vec<Json>>,
    has_explicit_class_exports: bool,
    class_exports: HashMap<(String, String, String), ClassExportManifest>,
    types: Vec<TypeDef>,
    by_class: HashMap<usize, TypeId>,
    by_enum: HashMap<usize, TypeId>,
    by_iface: HashMap<usize, TypeId>,
    interfaces: HashMap<TypeId, ThinPtr<InterfaceObject>>,
    packages: Vec<ThinPtr<PackageObject>>,
    pending: Vec<(TypeId, ThinPtr<ClassObject>)>,
    alias_templates: HashMap<(String, String, String), Json>,
    alias_keys: Vec<(String, String, String)>,
    alias_objs: HashMap<(String, String, String), ThinPtr<TypeAliasObject>>,
    alias_stack: Vec<u32>,
}

fn layout_of(obj: ThinPtr<Object>) -> ObjectLayout {
    unsafe { (*obj.addr().as_ptr().cast::<ObjectHeader>()).layout }
}

impl Builder {
    unsafe fn type_object(&mut self, ty: *const TypeObject) -> Ty {
        if ty.is_null() {
            return Ty::Unknown;
        }
        unsafe { self.realized(&(*ty).ty) }
    }

    unsafe fn realized(&mut self, ty: &RealizedTy<TypeHead>) -> Ty {
        match ty {
            RealizedTy::Null => Ty::Null,
            RealizedTy::Bool => Ty::Bool,
            RealizedTy::Int => Ty::Int,
            RealizedTy::Float => Ty::Float,
            RealizedTy::String => Ty::String,
            RealizedTy::Uint8Array => Ty::Bytes,
            RealizedTy::Bigint => Ty::Bigint,
            RealizedTy::Literal(lit, _) => Ty::Literal(lit_of(lit)),
            RealizedTy::Class(head, args) => {
                let args = args.iter().map(|a| unsafe { self.realized(a) }).collect();
                unsafe { self.head(*head, args) }
            }
            RealizedTy::Enum(head) => unsafe { self.head(*head, Vec::new()) },
            RealizedTy::EnumVariant(head, variant) => {
                let en = unsafe { self.head(*head, Vec::new()) };
                self.variant(en, variant.as_str())
            }
            RealizedTy::Interface(head, args, assoc) => {
                let args = args.iter().map(|a| unsafe { self.realized(a) }).collect();
                let assoc = assoc
                    .iter()
                    .map(|(k, v)| (k.to_string(), unsafe { self.realized(v) }))
                    .collect();
                unsafe { self.iface_head(*head, args, assoc) }
            }
            RealizedTy::List(inner) => Ty::List(Box::new(unsafe { self.realized(inner) })),
            RealizedTy::Map { key, value } => Ty::Map(
                Box::new(unsafe { self.realized(key) }),
                Box::new(unsafe { self.realized(value) }),
            ),
            RealizedTy::Tuple(items) => {
                Ty::Tuple(items.iter().map(|t| unsafe { self.realized(t) }).collect())
            }
            RealizedTy::Union(members) => flatten(
                members
                    .iter()
                    .map(|t| unsafe { self.realized(t) })
                    .collect(),
            ),
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => {
                let param_layout = if params
                    .iter()
                    .any(|p| p.mode == baml_type::FunctionParamMode::Optional)
                {
                    params
                        .iter()
                        .map(|p| {
                            if p.mode == baml_type::FunctionParamMode::Optional {
                                Some(p.name.as_deref().unwrap_or("").to_string())
                            } else {
                                None
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Ty::Function(Box::new(FnTy {
                    params: params
                        .iter()
                        .map(|p| unsafe { self.realized(&p.ty) })
                        .collect(),
                    param_layout,
                    ret: unsafe { self.realized(ret) },
                    throws: unsafe { self.realized(throws) },
                }))
            }
            RealizedTy::Future(v, e) => Ty::Future(
                Box::new(unsafe { self.realized(v) }),
                Box::new(unsafe { self.realized(e) }),
            ),
            RealizedTy::TypeAlias(head) => unsafe { self.head(*head, Vec::new()) },
            RealizedTy::Unknown => Ty::Unknown,
            RealizedTy::Never => Ty::Never,
            RealizedTy::Type => Ty::Type,
            _ => Ty::Erased,
        }
    }

    unsafe fn head(&mut self, head: TypeHead, args: Vec<Ty>) -> Ty {
        let decl = head.declaration();
        match layout_of(decl) {
            ObjectLayout::Class => unsafe { self.class_obj(decl.cast(), args) },
            ObjectLayout::Enum => unsafe { self.enum_obj(decl.cast()) },
            ObjectLayout::Interface => unsafe { self.iface_obj(decl.cast(), args, Vec::new()) },
            ObjectLayout::TypeAlias => unsafe { self.alias_obj(decl.cast()) },
            _ => Ty::Erased,
        }
    }

    unsafe fn iface_head(&mut self, head: TypeHead, args: Vec<Ty>, assoc: Vec<(String, Ty)>) -> Ty {
        let decl = head.declaration();
        match layout_of(decl) {
            ObjectLayout::Interface => unsafe { self.iface_obj(decl.cast(), args, assoc) },
            _ => Ty::Erased,
        }
    }

    unsafe fn alias_obj(&mut self, alias: ThinPtr<TypeAliasObject>) -> Ty {
        let a = unsafe { alias.as_ref() };
        self.note_package(a.package);
        let key = (
            a.package
                .map(|p| unsafe { p.as_ref() }.claimed_name.to_string())
                .unwrap_or_default(),
            a.namespace_path
                .as_deref()
                .map(str::to_string)
                .unwrap_or_default(),
            a.name.to_string(),
        );
        self.alias_objs.entry(key.clone()).or_insert(alias);
        let id = self.alias_id(key);
        if self.alias_stack.contains(&id) {
            return Ty::AliasRef(id);
        }
        self.alias_stack.push(id);
        let body = unsafe { self.realized(&a.definition) };
        self.alias_stack.pop();
        Ty::Alias(id, Box::new(body))
    }

    fn alias_id(&mut self, key: (String, String, String)) -> u32 {
        match self.alias_keys.iter().position(|k| *k == key) {
            Some(i) => i as u32,
            None => {
                self.alias_keys.push(key);
                (self.alias_keys.len() - 1) as u32
            }
        }
    }

    fn variant(&self, en: Ty, variant: &str) -> Ty {
        match en {
            Ty::Enum(id) => {
                let idx = match &self.types[id as usize].kind {
                    TypeKind::Enum { variants } => variants.iter().position(|v| v == variant),
                    _ => None,
                };
                idx.map_or(Ty::Erased, |i| Ty::EnumVariant(id, i as u32))
            }
            other => other,
        }
    }

    unsafe fn template(&mut self, ty: &TyTemplate<TypeHead>) -> Ty {
        match ty {
            TyTemplate::Null => Ty::Null,
            TyTemplate::Bool => Ty::Bool,
            TyTemplate::Int => Ty::Int,
            TyTemplate::Float => Ty::Float,
            TyTemplate::String => Ty::String,
            TyTemplate::Uint8Array => Ty::Bytes,
            TyTemplate::Bigint => Ty::Bigint,
            TyTemplate::Literal(lit, _) => Ty::Literal(lit_of(lit)),
            TyTemplate::Class(head, args) => {
                let args = args.iter().map(|a| unsafe { self.template(a) }).collect();
                unsafe { self.head(*head, args) }
            }
            TyTemplate::Enum(head) | TyTemplate::TypeAlias(head) => unsafe {
                self.head(*head, Vec::new())
            },
            TyTemplate::Interface(head, args, assoc) => {
                let args = args.iter().map(|a| unsafe { self.template(a) }).collect();
                let assoc = assoc
                    .iter()
                    .map(|(k, v)| (k.to_string(), unsafe { self.template(v) }))
                    .collect();
                unsafe { self.iface_head(*head, args, assoc) }
            }
            TyTemplate::EnumVariant(head, v) => {
                let en = unsafe { self.head(*head, Vec::new()) };
                self.variant(en, v.as_str())
            }
            TyTemplate::List(inner) => Ty::List(Box::new(unsafe { self.template(inner) })),
            TyTemplate::Map { key, value } => Ty::Map(
                Box::new(unsafe { self.template(key) }),
                Box::new(unsafe { self.template(value) }),
            ),
            TyTemplate::Tuple(items) => {
                Ty::Tuple(items.iter().map(|t| unsafe { self.template(t) }).collect())
            }
            TyTemplate::Union(members) => flatten(
                members
                    .iter()
                    .map(|t| unsafe { self.template(t) })
                    .collect(),
            ),
            TyTemplate::Function {
                params,
                ret,
                throws,
            } => {
                let param_layout = if params
                    .iter()
                    .any(|p| p.mode == baml_type::FunctionParamMode::Optional)
                {
                    params
                        .iter()
                        .map(|p| {
                            if p.mode == baml_type::FunctionParamMode::Optional {
                                Some(p.name.as_deref().unwrap_or("").to_string())
                            } else {
                                None
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Ty::Function(Box::new(FnTy {
                    params: params
                        .iter()
                        .map(|p| unsafe { self.template(&p.ty) })
                        .collect(),
                    param_layout,
                    ret: unsafe { self.template(ret) },
                    throws: unsafe { self.template(throws) },
                }))
            }
            TyTemplate::Future(v, e) => Ty::Future(
                Box::new(unsafe { self.template(v) }),
                Box::new(unsafe { self.template(e) }),
            ),
            TyTemplate::TypeArgRef(i) => Ty::TypeParam(*i),
            TyTemplate::Unknown => Ty::Unknown,
            TyTemplate::Never => Ty::Never,
            TyTemplate::Type => Ty::Type,
            _ => Ty::Erased,
        }
    }

    /// A signature type from the manifest's template JSON (see
    /// `baml_cli/src/boundary_manifest.rs`, `template_json`): classes,
    /// enums and interfaces by package, namespace and name.
    fn template_json(&mut self, j: &Json) -> Ty {
        let k = j.get("k").and_then(Json::as_str).unwrap_or("");
        let sub = |b: &mut Self, key: &str| b.template_json(j.get(key).unwrap_or(&Json::Null));
        let all = |b: &mut Self, key: &str| -> Vec<Ty> {
            j.get(key)
                .and_then(Json::as_array)
                .map(|ts| ts.iter().map(|t| b.template_json(t)).collect())
                .unwrap_or_default()
        };
        match k {
            "null" => Ty::Null,
            "bool" => Ty::Bool,
            "int" => Ty::Int,
            "float" => Ty::Float,
            "string" => Ty::String,
            "bytes" => Ty::Bytes,
            "bigint" => Ty::Bigint,
            "unknown" => Ty::Unknown,
            "never" => Ty::Never,
            "type" => Ty::Type,
            // `ip`: an implementation's own type parameter, in a
            // projection's implementor pattern and binding (see `Projection`).
            "tp" | "ip" => Ty::TypeParam(j.get("i").and_then(Json::as_u64).unwrap_or(0) as u32),
            "lit" => Ty::Literal(if let Some(i) = j.get("int").and_then(Json::as_i64) {
                Lit::Int(i)
            } else if let Some(d) = j.get("bigint").and_then(Json::as_str) {
                Lit::Bigint(d.to_string())
            } else if let Some(f) = j.get("float").and_then(Json::as_str) {
                Lit::Float(f.to_string())
            } else if let Some(s) = j.get("string").and_then(Json::as_str) {
                Lit::String(s.into())
            } else {
                Lit::Bool(j.get("bool").and_then(Json::as_bool).unwrap_or(false))
            }),
            "list" => Ty::List(Box::new(sub(self, "of"))),
            "map" => Ty::Map(Box::new(sub(self, "key")), Box::new(sub(self, "value"))),
            "tuple" => Ty::Tuple(all(self, "items")),
            "union" => flatten(all(self, "members")),
            "fn" => Ty::Function(Box::new(FnTy {
                params: all(self, "params"),
                param_layout: j
                    .get("param_layout")
                    .and_then(Json::as_array)
                    .map(|arr| arr.iter().map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default(),
                ret: sub(self, "ret"),
                throws: sub(self, "throws"),
            })),
            "future" => Ty::Future(Box::new(sub(self, "of")), Box::new(sub(self, "throws"))),
            // A projection a substitution may resolve (see `Ty::Projection`).
            // With no implementor listed it stays a projection too, so an
            // instantiation that needs it is refused with its name.
            "proj" => {
                let impls: Vec<(Ty, Ty)> = j
                    .get("impls")
                    .and_then(Json::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .map(|it| {
                                let f = self.template_json(it.get("for").unwrap_or(&Json::Null));
                                let t = self.template_json(it.get("ty").unwrap_or(&Json::Null));
                                (f, t)
                            })
                            .filter(|(f, t)| !matches!(f, Ty::Erased) && !matches!(t, Ty::Erased))
                            .collect()
                    })
                    .unwrap_or_default();
                let member = j
                    .get("member")
                    .and_then(Json::as_str)
                    .unwrap_or("an associated type")
                    .to_string();
                Ty::Projection(
                    Box::new(sub(self, "base")),
                    Box::new(Projection { impls, member }),
                )
            }
            "alias" => {
                let s = |key: &str| j.get(key).and_then(Json::as_str).unwrap_or("").to_string();
                let key = (s("p"), s("ns"), s("n"));
                if let Some(obj) = self.alias_objs.get(&key).copied() {
                    return unsafe { self.alias_obj(obj) };
                }
                let Some(tpl) = self.alias_templates.get(&key).cloned() else {
                    return Ty::Erased;
                };
                let id = self.alias_id(key);
                if self.alias_stack.contains(&id) {
                    return Ty::AliasRef(id);
                }
                self.alias_stack.push(id);
                let body = self.template_json(&tpl);
                self.alias_stack.pop();
                Ty::Alias(id, Box::new(body))
            }
            "class" | "enum" | "variant" | "iface" => {
                let want = match k {
                    "class" => Want::Class,
                    "iface" => Want::Interface,
                    _ => Want::Enum,
                };
                let s = |key: &str| j.get(key).and_then(Json::as_str).unwrap_or("");
                let found =
                    self.packages.clone().into_iter().find_map(|p| unsafe {
                        find_in(&p.as_ref(), s("p"), s("ns"), s("n"), want)
                    });
                let Some(obj) = found else {
                    return Ty::Erased;
                };
                match k {
                    "class" => {
                        let args = all(self, "args");
                        unsafe { self.class_obj(obj.cast(), args) }
                    }
                    "iface" => {
                        let args = all(self, "args");
                        let assoc = j
                            .get("assoc")
                            .and_then(Json::as_array)
                            .map(|pairs| {
                                pairs
                                    .iter()
                                    .filter_map(|p| {
                                        let arr = p.as_array()?;
                                        if arr.len() == 2 {
                                            Some((
                                                arr[0].as_str()?.to_string(),
                                                self.template_json(&arr[1]),
                                            ))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        unsafe { self.iface_obj(obj.cast(), args, assoc) }
                    }
                    "variant" => {
                        let en = unsafe { self.enum_obj(obj.cast()) };
                        self.variant(en, s("v"))
                    }
                    _ => unsafe { self.enum_obj(obj.cast()) },
                }
            }
            _ => Ty::Erased,
        }
    }

    fn qualified_alias_name(&self, p: &str, ns: &str, n: &str) -> String {
        let mut out = String::new();
        if self.root_package.as_deref() != Some(p) && !p.is_empty() {
            out.push_str(p);
            out.push('.');
        }
        if !ns.is_empty() {
            out.push_str(ns);
            out.push('.');
        }
        out.push_str(n);
        out
    }

    fn note_package(&mut self, pkg: Option<ThinPtr<PackageObject>>) {
        let Some(p) = pkg else { return };
        if self.packages.iter().any(|q| q.addr() == p.addr()) {
            return;
        }
        self.packages.push(p);
        let pkg = unsafe { p.as_ref() };
        let deps: Vec<ThinPtr<Object>> = unsafe { pkg.dependencies.as_slice_unchecked() }
            .iter()
            .map(|e| e.target)
            .filter(|t| layout_of(*t) == ObjectLayout::Package)
            .collect();
        for d in deps {
            self.note_package(Some(unsafe { d.cast::<PackageObject>() }));
        }
    }

    fn class_by_qualified_name(&self, q: &str) -> Option<TypeId> {
        self.types
            .iter()
            .position(|t| t.qualified_name == q)
            .map(|i| i as TypeId)
    }

    fn qualified(
        &self,
        pkg: Option<&ThinPtr<PackageObject>>,
        ns: Option<&str>,
        name: &str,
    ) -> String {
        let mut out = String::new();
        if let Some(p) = pkg {
            let pkg_name: &str = &unsafe { p.as_ref() }.claimed_name;
            if self.root_package.as_deref() != Some(pkg_name) {
                out.push_str(pkg_name);
                out.push('.');
            }
        }
        if let Some(ns) = ns
            && !ns.is_empty()
        {
            out.push_str(ns);
            out.push('.');
        }
        out.push_str(name);
        out
    }

    unsafe fn class_obj(&mut self, class: ThinPtr<ClassObject>, args: Vec<Ty>) -> Ty {
        let key = class.addr().as_ptr() as usize;
        let id = match self.by_class.get(&key) {
            Some(&id) => id,
            None => {
                let c = unsafe { class.as_ref() };
                self.note_package(*c.package());
                let name = c.name().to_string();
                let qualified_name =
                    self.qualified(c.package().as_ref(), c.namespace_path().as_deref(), &name);
                let host_value = qualified_name == HOST_VALUE_CLASS;
                let pkg_key = c
                    .package()
                    .map(|p| unsafe { p.as_ref() }.claimed_name.to_string())
                    .unwrap_or_default();
                let ns_key = c
                    .namespace_path()
                    .as_deref()
                    .map(str::to_string)
                    .unwrap_or_default();
                let class_export = self
                    .class_exports
                    .get(&(pkg_key, ns_key, name.clone()))
                    .cloned();
                let opaque = !host_value && c.kind().contains(bex2_heap_types::ClassKind::RUST);
                let exported = !self.has_explicit_class_exports || class_export.is_some();
                let constructible = if let Some(ce) = &class_export {
                    ce.constructible
                } else if self.has_explicit_class_exports {
                    false
                } else {
                    !opaque
                };
                let id = self.types.len() as TypeId;
                self.types.push(TypeDef {
                    name,
                    qualified_name,
                    kind: if host_value {
                        TypeKind::HostValue
                    } else if opaque {
                        TypeKind::Opaque
                    } else {
                        TypeKind::Class {
                            fields: Vec::new(),
                            constructible,
                            exported,
                            physical_field_tys: Vec::new(),
                        }
                    },
                    type_params: u32::from(*c.type_args()),
                    runtime: RuntimeType::Class(class),
                });
                self.by_class.insert(key, id);
                if !opaque && !host_value {
                    self.pending.push((id, class));
                }
                id
            }
        };
        let def = &self.types[id as usize];
        match def.kind {
            TypeKind::Opaque => Ty::Opaque(id),
            TypeKind::HostValue => Ty::HostValue,
            _ if def.type_params > 0 => Ty::Generic(id, pad(args, def.type_params)),
            _ => Ty::Class(id),
        }
    }

    unsafe fn enum_obj(&mut self, en: ThinPtr<EnumObject>) -> Ty {
        let key = en.addr().as_ptr() as usize;
        if let Some(&id) = self.by_enum.get(&key) {
            return Ty::Enum(id);
        }
        let e = unsafe { en.as_ref() };
        self.note_package(*e.package());
        let name = e.name().to_string();
        let qualified_name =
            self.qualified(e.package().as_ref(), e.namespace_path().as_deref(), &name);
        let variants = e
            .variants()
            .iter()
            .map(|v| unsafe { v.as_ref() }.name.to_string())
            .collect();
        let id = self.types.len() as TypeId;
        self.types.push(TypeDef {
            name,
            qualified_name,
            kind: TypeKind::Enum { variants },
            type_params: 0,
            runtime: RuntimeType::Enum(en),
        });
        self.by_enum.insert(key, id);
        Ty::Enum(id)
    }

    unsafe fn iface_obj(
        &mut self,
        iface: ThinPtr<InterfaceObject>,
        args: Vec<Ty>,
        assoc: Vec<(String, Ty)>,
    ) -> Ty {
        let key = iface.addr().as_ptr() as usize;
        if let Some(&id) = self.by_iface.get(&key) {
            return Ty::Interface(id, args, assoc);
        }
        let i = unsafe { iface.as_ref() };
        self.note_package(Some(*i.package()));
        let name = i.name().to_string();
        let qualified_name =
            self.qualified(Some(i.package()), i.namespace_path().as_deref(), &name);
        let id = self.types.len() as TypeId;
        self.types.push(TypeDef {
            name,
            qualified_name,
            kind: TypeKind::Interface { fields: Vec::new() },
            type_params: u32::from(*i.type_args()),
            runtime: RuntimeType::Interface(iface),
        });
        self.by_iface.insert(key, id);
        self.interfaces.insert(id, iface);
        Ty::Interface(id, args, assoc)
    }

    fn finish_pending(&mut self) {
        // In listing order, so ids discovered through fields follow the
        // order of the classes that name them.
        let mut next = 0;
        while next < self.pending.len() {
            let (id, class) = self.pending[next];
            next += 1;
            let c = unsafe { class.as_ref() };
            let pkg = *c.package();
            let key = (
                pkg.map(|p| unsafe { p.as_ref() }.claimed_name.to_string())
                    .unwrap_or_default(),
                c.namespace_path()
                    .as_deref()
                    .map(str::to_string)
                    .unwrap_or_default(),
                c.name().to_string(),
            );
            let templates = self
                .generic_fields
                .get(&key)
                .filter(|t| t.len() == c.fields().len())
                .cloned();
            let class_export = self.class_exports.get(&key).cloned();
            let physical_field_tys: Vec<Ty> = c
                .fields()
                .iter()
                .enumerate()
                .map(|(i, f)| match &templates {
                    Some(t) => self.template_json(&t[i]),
                    None => unsafe { self.template(&f.ty) },
                })
                .collect();
            let (fields, constructible, exported) = if let Some(ce) = class_export {
                let fields = ce
                    .slots
                    .iter()
                    .filter_map(|&slot| {
                        let f = c.fields().get(slot)?;
                        Some(Field {
                            name: f.name.to_string(),
                            ty: physical_field_tys.get(slot).cloned().unwrap_or(Ty::Unknown),
                            slot_index: slot,
                        })
                    })
                    .collect();
                (fields, ce.constructible, true)
            } else if self.has_explicit_class_exports {
                // Registered only internally (e.g. via projection metadata) without an
                // export entry: keep identity + physical_field_tys for projection and
                // interface access, but expose no fields, forbid host construction, and
                // redact in `repr`.
                (Vec::new(), false, false)
            } else {
                let fields = c
                    .fields()
                    .iter()
                    .enumerate()
                    .map(|(i, f)| Field {
                        name: f.name.to_string(),
                        ty: physical_field_tys.get(i).cloned().unwrap_or(Ty::Unknown),
                        slot_index: i,
                    })
                    .collect();
                (fields, true, true)
            };
            self.types[id as usize].kind = TypeKind::Class {
                fields,
                constructible,
                exported,
                physical_field_tys,
            };
        }
        self.pending.clear();
    }
}

fn lit_of(lit: &Literal) -> Lit {
    match lit {
        Literal::Int(i) => Lit::Int(*i),
        Literal::Bigint(b) => Lit::Bigint(b.to_string()),
        Literal::Float(f) => Lit::Float(f.clone()),
        Literal::String(s) => Lit::String(s.as_str().into()),
        Literal::Bool(b) => Lit::Bool(*b),
    }
}

/// The flat form of a union (README, "Unions and optionals").
///
/// A recursive alias whose body is a union (`json`, `type T = int | T[]`)
/// is one member only while it stands alone. Next to null or another member
/// its members join the flat list, as `describe` (which writes an alias as
/// its body) needs: `json?` is `json`, and `DeepTree?` is an optional of
/// `DeepTree`'s members, not an optional of an optional or of a union. When
/// that list is exactly the alias's body (`json?`), the alias itself stays,
/// with its name and its checks.
pub fn flatten(members: Vec<Ty>) -> Ty {
    fn union_alias(t: &Ty) -> bool {
        matches!(t, Ty::Alias(_, body) if matches!(**body, Ty::Union(_) | Ty::Optional(_)))
    }
    fn flat_members(t: &Ty) -> &[Ty] {
        match t {
            Ty::Optional(inner) => match &**inner {
                Ty::Union(ms) => ms,
                other => std::slice::from_ref(other),
            },
            Ty::Union(ms) => ms,
            _ => &[],
        }
    }
    let joined = flatten_with(members.clone(), false);
    let Some(alias) = flat_members(&joined)
        .iter()
        .find(|t| union_alias(t))
        .cloned()
    else {
        return joined;
    };
    let spliced = flatten_with(members, true);
    match alias {
        Ty::Alias(_, ref body) if **body == spliced => alias,
        _ => spliced,
    }
}

fn flatten_with(members: Vec<Ty>, splice: bool) -> Ty {
    fn collect(t: Ty, out: &mut Vec<Ty>, nullable: &mut bool, splice: bool) {
        match t {
            Ty::Null => *nullable = true,
            Ty::Optional(inner) => {
                *nullable = true;
                collect(*inner, out, nullable, splice);
            }
            Ty::Union(ms) => {
                for m in ms {
                    collect(m, out, nullable, splice);
                }
            }
            Ty::Alias(_, body) if splice && matches!(*body, Ty::Union(_) | Ty::Optional(_)) => {
                collect(*body, out, nullable, splice);
            }
            other => {
                if !out.contains(&other) {
                    out.push(other);
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut nullable = false;
    for m in members {
        collect(m, &mut out, &mut nullable, splice);
    }
    // Format 5 has no enum variant type: a variant is its enum there. So a
    // variant next to its own enum, or two variants of one enum, fold into
    // the enum (at the first one's place), as the old compiler's union did
    // (`Color | Color.Red` is `Color`); a lone variant stays.
    let enum_of = |t: &Ty| match t {
        Ty::Enum(id) | Ty::EnumVariant(id, _) => Some(*id),
        _ => None,
    };
    let mut i = 0;
    while i < out.len() {
        if let Some(id) = enum_of(&out[i])
            && out.iter().filter(|t| enum_of(t) == Some(id)).count() > 1
        {
            out[i] = Ty::Enum(id);
            let mut j = i + 1;
            while j < out.len() {
                if enum_of(&out[j]) == Some(id) {
                    out.remove(j);
                } else {
                    j += 1;
                }
            }
        }
        i += 1;
    }
    let core = match out.len() {
        0 => return Ty::Null,
        1 => out.pop().unwrap_or(Ty::Null),
        _ => Ty::Union(out),
    };
    if nullable {
        Ty::Optional(Box::new(core))
    } else {
        core
    }
}

#[derive(Clone, Copy)]
enum Want {
    Class,
    Enum,
    Interface,
}

unsafe fn find_in(
    pkg: &PackageObject,
    pkg_name: &str,
    ns: &str,
    name: &str,
    want: Want,
) -> Option<ThinPtr<Object>> {
    if &*pkg.claimed_name != pkg_name {
        return None;
    }
    match want {
        Want::Class => unsafe { pkg.classes.as_slice_unchecked() }
            .iter()
            .find(|e| &*e.key.name == name && *e.key.namespace == *ns)
            .map(|e| unsafe { e.value.cast() }),
        Want::Enum => unsafe { pkg.enums.as_slice_unchecked() }
            .iter()
            .find(|e| &*e.key.name == name && *e.key.namespace == *ns)
            .map(|e| unsafe { e.value.cast() }),
        Want::Interface => unsafe { pkg.interfaces.as_slice_unchecked() }
            .iter()
            .find(|e| &*e.key.name == name && *e.key.namespace == *ns)
            .map(|e| unsafe { e.value.cast() }),
    }
}

fn head_name(head: &TypeHead) -> String {
    RealizedTy::<TypeHead>::Enum(*head).to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{FnTy, Program, Ty, flatten};

    #[test]
    fn flatten_follows_the_readme() {
        let t = flatten(vec![
            flatten(vec![flatten(vec![Ty::Int, Ty::String]), Ty::Null]),
            Ty::Bool,
        ]);
        assert_eq!(
            t,
            Ty::Optional(Box::new(Ty::Union(vec![Ty::Int, Ty::String, Ty::Bool])))
        );
        let t = flatten(vec![
            Ty::Optional(Box::new(Ty::Union(vec![Ty::Int, Ty::Bool]))),
            Ty::Bool,
        ]);
        assert_eq!(
            t,
            Ty::Optional(Box::new(Ty::Union(vec![Ty::Int, Ty::Bool])))
        );
        assert_eq!(flatten(vec![Ty::Null]), Ty::Null);
        assert_eq!(
            flatten(vec![Ty::Enum(3), Ty::EnumVariant(3, 0)]),
            Ty::Enum(3)
        );
        assert_eq!(
            flatten(vec![Ty::Int, Ty::EnumVariant(3, 1), Ty::EnumVariant(3, 0)]),
            Ty::Union(vec![Ty::Int, Ty::Enum(3)])
        );
        assert_eq!(
            flatten(vec![Ty::EnumVariant(3, 1), Ty::Int]),
            Ty::Union(vec![Ty::EnumVariant(3, 1), Ty::Int])
        );
        assert_eq!(flatten(vec![Ty::Int]), Ty::Int);
    }

    #[test]
    fn recursive_aliases_join_the_flat_member_list() {
        let opt = |t: Ty| Ty::Optional(Box::new(t));
        let body = opt(Ty::Union(vec![
            Ty::Int,
            Ty::List(Box::new(Ty::AliasRef(0))),
        ]));
        let json = Ty::Alias(0, Box::new(body));
        assert_eq!(flatten(vec![json.clone()]), json);
        assert_eq!(flatten(vec![Ty::Null, json.clone()]), json);
        assert_eq!(
            flatten(vec![json.clone(), Ty::String]),
            opt(Ty::Union(vec![
                Ty::Int,
                Ty::List(Box::new(Ty::AliasRef(0))),
                Ty::String
            ]))
        );
        let tree_body = Ty::Union(vec![Ty::Int, Ty::List(Box::new(Ty::AliasRef(1)))]);
        let tree = Ty::Alias(1, Box::new(tree_body.clone()));
        assert_eq!(flatten(vec![Ty::Null, tree]), opt(tree_body));
        assert_eq!(
            Program::substitute(&opt(Ty::TypeParam(0)), std::slice::from_ref(&json)),
            json
        );
        let list = Ty::Alias(2, Box::new(Ty::List(Box::new(Ty::AliasRef(2)))));
        assert_eq!(flatten(vec![Ty::Null, list.clone()]), opt(list));
    }

    #[test]
    fn substitute_flattens_again() {
        let t = Ty::Optional(Box::new(Ty::Union(vec![Ty::TypeParam(0), Ty::Int])));
        let got = Program::substitute(&t, &[Ty::Union(vec![Ty::Int, Ty::String])]);
        assert_eq!(
            got,
            Ty::Optional(Box::new(Ty::Union(vec![Ty::Int, Ty::String])))
        );
        assert_eq!(
            Program::substitute(&Ty::TypeParam(3), &[]),
            Ty::TypeParam(3)
        );
    }

    fn toy() -> Program {
        let def = |name: &str, kind, type_params| super::TypeDef {
            name: name.to_string(),
            qualified_name: name.to_string(),
            kind,
            type_params,
            runtime: super::RuntimeType::None,
        };
        let types = vec![
            def(
                "Person",
                super::TypeKind::Class {
                    fields: Vec::new(),
                    constructible: true,
                    exported: true,
                    physical_field_tys: Vec::new(),
                },
                0,
            ),
            def(
                "Box",
                super::TypeKind::Class {
                    fields: Vec::new(),
                    constructible: true,
                    exported: true,
                    physical_field_tys: Vec::new(),
                },
                1,
            ),
            def(
                "Mood",
                super::TypeKind::Enum {
                    variants: vec!["Happy".to_string()],
                },
                0,
            ),
        ];
        let by_name = types
            .iter()
            .enumerate()
            .map(|(i, t)| (t.qualified_name.clone(), i as u32))
            .collect();
        Program {
            functions: Vec::new(),
            types,
            not_exported: Vec::new(),
            by_class: HashMap::default(),
            by_enum: HashMap::default(),
            by_iface: HashMap::default(),
            by_name,
            interfaces: HashMap::default(),
            aliases: Vec::new(),
            derived: std::sync::Mutex::new(Vec::new()),
            has_explicit_class_exports: false,
            derived_base: 0,
        }
    }

    #[test]
    fn types_from_describe() {
        let p = toy();
        let t = |j: serde_json::Value| p.ty_from_describe(&j).unwrap();
        assert_eq!(
            t(
                serde_json::json!({"kind": "list", "of": {"kind": "optional", "of": {"kind": "int"}}})
            ),
            Ty::List(Box::new(Ty::Optional(Box::new(Ty::Int))))
        );
        assert_eq!(
            t(serde_json::json!({"kind": "class", "id": 0, "name": "Person"})),
            Ty::Class(0)
        );
        assert_eq!(
            t(
                serde_json::json!({"kind": "class", "qualified_name": "Box", "args": [{"kind": "string"}]})
            ),
            Ty::Generic(1, vec![Ty::String])
        );
        assert_eq!(
            t(serde_json::json!({"kind": "class", "id": 1})),
            Ty::Generic(1, vec![Ty::Erased])
        );
        assert_eq!(t(serde_json::json!({"kind": "enum", "id": 2})), Ty::Enum(2));
        assert_eq!(
            t(
                serde_json::json!({"kind": "union", "members": [{"kind": "int"}, {"kind": "null"}, {"kind": "string"}]})
            ),
            Ty::Optional(Box::new(Ty::Union(vec![Ty::Int, Ty::String])))
        );
        assert_eq!(
            t(serde_json::json!({"kind": "literal", "value": "5", "bigint": true})),
            Ty::Literal(super::Lit::Bigint("5".to_string()))
        );
        assert_eq!(
            t(
                serde_json::json!({"kind": "function", "params": [{"kind": "int"}], "returns": {"kind": "bool"}, "throws": {"kind": "never"}})
            ),
            Ty::Function(Box::new(FnTy {
                params: vec![Ty::Int],
                param_layout: Vec::new(),
                ret: Ty::Bool,
                throws: Ty::Never
            }))
        );
        assert!(
            p.ty_from_describe(&serde_json::json!({"kind": "class", "id": 9}))
                .is_err()
        );
        assert!(
            p.ty_from_describe(&serde_json::json!({"kind": "erased"}))
                .is_err()
        );
        let sig = Ty::Generic(1, vec![Ty::List(Box::new(Ty::TypeParam(0)))]);
        assert_eq!(
            Program::substitute(&sig, &[t(serde_json::json!({"kind": "int"}))]),
            Ty::Generic(1, vec![Ty::List(Box::new(Ty::Int))])
        );
    }

    #[test]
    fn exact_function_types() {
        let f = |params: Vec<Ty>, ret: Ty| FnTy {
            params,
            param_layout: Vec::new(),
            ret,
            throws: Ty::Unknown,
        };
        assert!(f(vec![Ty::Int], Ty::List(Box::new(Ty::String))).exact());
        assert!(!f(vec![Ty::TypeParam(0)], Ty::Int).exact());
        assert!(
            f(
                vec![Ty::Int],
                Ty::Future(Box::new(Ty::Int), Box::new(Ty::Never))
            )
            .exact()
        );
        assert!(
            f(
                vec![Ty::Function(Box::new(f(vec![Ty::Int], Ty::Int)))],
                Ty::Int
            )
            .exact()
        );
        assert!(
            !f(
                vec![Ty::Function(Box::new(f(vec![Ty::TypeParam(0)], Ty::Int)))],
                Ty::Int
            )
            .exact()
        );
        assert!(!f(vec![Ty::List(Box::new(Ty::Erased))], Ty::Int).exact());
    }
}
