//! The type model: every fact about the program's functions and types that
//! the rest of the library reads, built once at `baml_lib_init`.
//!
//! **Seam (frozen for phase 1).** Track A owns this file and `describe.rs`;
//! the decoder, the encoder, the library and the host functions read types
//! only through [`Program`], [`Function`], [`TypeDef`] and [`Ty`]. Nobody
//! outside this file looks at `TypeObject`, `RealizedTy`, `TyTemplate` or
//! the export table.
//!
//! Sources, in this base (`3686e0dca9`):
//! - the run-time export table `baml_export_table` (`bex2_abi::ExportTable`):
//!   function names, docs, parameter names and types, `has_default`, the
//!   result type, the trampoline; every type there is a `TypeObject` whose
//!   `ty` is a `RealizedTy<TypeHead>` (class and enum heads point at their
//!   `ClassObject` / `EnumObject`);
//! - the class and enum objects themselves: fields in order (their types are
//!   `TyTemplate`s naming classes by qualified name, resolved here through the
//!   owning package and its dependencies, as `bex2_runtime::json` does),
//!   variants in order;
//! - the pack-time manifest (`manifest.rs`): what the table does not carry
//!   (throws types, may-wait, methods, type parameters, default digests).
//!
//! Unions are flattened here, once, by the rule of the README ("Unions and
//! optionals"): a [`Ty`] never holds a union inside a union, and null is
//! always one [`Ty::Optional`] around the rest.

use std::collections::HashMap;

use baml_type::{Literal, RealizedTy, TyTemplate};
use bex2_abi::{ExportTable, ExportedFunc, ExportedParam, TrampolineFn};
use bex2_heap_types::{
    ClassObject, EnumObject, Object, ObjectHeader, ObjectLayout, PackageObject, ThinPtr, TypeHead,
    TypeObject,
};

use crate::manifest::Manifest;

/// Index into [`Program::functions`]: the function id of the C API.
pub type FuncId = u32;
/// Index into [`Program::types`]: the type id of the C API.
pub type TypeId = u32;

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
    /// A class `describe` lists with its fields.
    Class(TypeId),
    /// A class that crosses as a handle (private field, Rust-backed, ...).
    Opaque(TypeId),
    Enum(TypeId),
    /// One variant of an enum, as a type.
    EnumVariant(TypeId, u32),
    Interface(TypeId),
    List(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Tuple(Vec<Ty>),
    /// `T?`: one presence byte, then `T` (never a second optional inside).
    Optional(Box<Ty>),
    /// Two or more flat members, none of them null, an optional or a union.
    Union(Vec<Ty>),
    Function(Box<FnTy>),
    Future(Box<Ty>, Box<Ty>),
    /// `baml.host.Value`.
    HostValue,
    Unknown,
    Never,
    /// A type parameter, the self-reference of a recursive alias, a resource
    /// or prompt type: no value is accepted from a host there.
    Erased,
    /// `reflect.Type`: refused in both directions.
    Type,
    // seam change 1: stub, the owner's file wins at merge
    /// The i-th type parameter of the enclosing generic declaration.
    TypeParam(u32),
    // seam change 1: stub, the owner's file wins at merge
    /// An instantiated generic class with its type arguments.
    Generic(TypeId, Vec<Ty>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Int(i64),
    Bigint(String),
    Float(String),
    String(String),
    Bool(bool),
}

/// A function type (`(A, B) -> R throws E`).
#[derive(Clone, Debug, PartialEq)]
pub struct FnTy {
    pub params: Vec<Ty>,
    pub ret: Ty,
    /// `Unknown` when the source wrote no `throws` clause.
    pub throws: Ty,
}

pub struct Param {
    pub name: String,
    pub ty: Ty,
    pub has_default: bool,
}

/// One exported function.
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
    /// The uniform C-ABI entry the engine calls.
    pub trampoline: TrampolineFn,
}

pub enum TypeKind {
    Class { fields: Vec<Field> },
    Opaque,
    Enum { variants: Vec<String> },
    Interface,
    HostValue,
}

pub struct Field {
    pub name: String,
    pub ty: Ty,
}

/// One entry of the type list.
pub struct TypeDef {
    pub name: String,
    pub qualified_name: String,
    pub kind: TypeKind,
    pub type_params: u32,
    /// The run-time object the decoder allocates with.
    pub runtime: RuntimeType,
}

/// The run-time object behind a type id, for the codec only (it allocates
/// instances and enum values with it, and compares an instance's class).
#[derive(Clone, Copy, Debug)]
pub enum RuntimeType {
    Class(ThinPtr<ClassObject>),
    Enum(ThinPtr<EnumObject>),
    None,
}

// SAFETY: class and enum objects live in static arenas for the program's life.
unsafe impl Send for RuntimeType {}
unsafe impl Sync for RuntimeType {}

/// The program, as the library sees it.
pub struct Program {
    pub functions: Vec<Function>,
    pub types: Vec<TypeDef>,
    by_class: HashMap<usize, TypeId>,
    by_enum: HashMap<usize, TypeId>,
}

impl Program {
    /// Builds the model from the export table and the manifest.
    ///
    /// # Safety
    /// `table` is the program's `baml_export_table`, after
    /// `baml_rt_init_static_metadata` patched its type pointers (that is,
    /// after program init ran).
    pub unsafe fn new(table: &'static ExportTable, manifest: &Manifest) -> Result<Self, String> {
        let mut b = Builder::default();
        let funcs: &[ExportedFunc] = if table.func_count == 0 || table.funcs_ptr.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(table.funcs_ptr, table.func_count) }
        };
        let mut functions = Vec::with_capacity(funcs.len());
        for (i, f) in funcs.iter().enumerate() {
            let params: &[ExportedParam] = if f.param_count == 0 || f.params_ptr.is_null() {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(f.params_ptr, f.param_count) }
            };
            let name = unsafe { raw_str(f.name_ptr, f.name_len) }.to_string();
            let facts = manifest.function(i);
            functions.push(Function {
                qualified_name: facts
                    .and_then(|m| m.qualified_name.clone())
                    .unwrap_or_else(|| name.clone()),
                name,
                doc: unsafe { raw_str(f.doc_ptr, f.doc_len) }.to_string(),
                params: params
                    .iter()
                    .map(|p| Param {
                        name: unsafe { raw_str(p.name_ptr, p.name_len) }.to_string(),
                        ty: unsafe { b.type_object(p.ty) },
                        has_default: p.has_default != 0,
                    })
                    .collect(),
                returns: unsafe { b.type_object(f.return_ty) },
                // TODO(track A): the throws type is not in the export table.
                throws: Ty::Unknown,
                may_wait: facts.is_none_or(|m| m.may_wait),
                method_of: None,
                type_params: 0,
                trampoline: f.trampoline,
            });
        }
        b.finish_pending();
        Ok(Self {
            functions,
            types: b.types,
            by_class: b.by_class,
            by_enum: b.by_enum,
        })
    }

    pub fn function(&self, id: FuncId) -> Option<&Function> {
        self.functions.get(id as usize)
    }

    pub fn type_def(&self, id: TypeId) -> &TypeDef {
        &self.types[id as usize]
    }

    /// The type id of a run-time class (an instance's class), if listed.
    pub fn class_id(&self, class: ThinPtr<ClassObject>) -> Option<TypeId> {
        self.by_class
            .get(&(class.addr().as_ptr() as usize))
            .copied()
    }

    /// The type id of a run-time enum, if listed.
    pub fn enum_id(&self, en: ThinPtr<EnumObject>) -> Option<TypeId> {
        self.by_enum.get(&(en.addr().as_ptr() as usize)).copied()
    }

    /// Fields of a listed class (empty for anything else).
    pub fn fields(&self, id: TypeId) -> &[Field] {
        match &self.type_def(id).kind {
            TypeKind::Class { fields } => fields,
            _ => &[],
        }
    }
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
    types: Vec<TypeDef>,
    by_class: HashMap<usize, TypeId>,
    by_enum: HashMap<usize, TypeId>,
    /// Classes listed but whose fields are not read yet (fields can name
    /// classes that are listed later, and themselves).
    pending: Vec<(TypeId, ThinPtr<ClassObject>)>,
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
            RealizedTy::Class(head, _args) => unsafe { self.class_head(*head) },
            RealizedTy::Enum(head) => unsafe { self.enum_head(*head) },
            RealizedTy::EnumVariant(head, variant) => match unsafe { self.enum_head(*head) } {
                Ty::Enum(id) => {
                    let idx = match &self.types[id as usize].kind {
                        TypeKind::Enum { variants } => {
                            variants.iter().position(|v| v == variant.as_str())
                        }
                        _ => None,
                    };
                    idx.map_or(Ty::Erased, |i| Ty::EnumVariant(id, i as u32))
                }
                other => other,
            },
            RealizedTy::List(inner) => Ty::List(Box::new(unsafe { self.realized(inner) })),
            RealizedTy::Map { key, value } => Ty::Map(
                Box::new(unsafe { self.realized(key) }),
                Box::new(unsafe { self.realized(value) }),
            ),
            RealizedTy::Tuple(items) => {
                Ty::Tuple(items.iter().map(|t| unsafe { self.realized(t) }).collect())
            }
            RealizedTy::Union(members) => {
                let tys: Vec<Ty> = members
                    .iter()
                    .map(|t| unsafe { self.realized(t) })
                    .collect();
                flatten(tys)
            }
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => Ty::Function(Box::new(FnTy {
                params: params
                    .iter()
                    .map(|p| unsafe { self.realized(&p.ty) })
                    .collect(),
                ret: unsafe { self.realized(ret) },
                throws: unsafe { self.realized(throws) },
            })),
            RealizedTy::Future(v, e) => Ty::Future(
                Box::new(unsafe { self.realized(v) }),
                Box::new(unsafe { self.realized(e) }),
            ),
            RealizedTy::Unknown => Ty::Unknown,
            RealizedTy::Never => Ty::Never,
            RealizedTy::Type => Ty::Type,
            // TODO(track A): interfaces get a type id; recursive aliases stay erased.
            _ => Ty::Erased,
        }
    }

    /// A field type: a template naming classes by qualified name, resolved
    /// through `pkg` and its dependencies.
    unsafe fn template(&mut self, ty: &TyTemplate, pkg: Option<ThinPtr<PackageObject>>) -> Ty {
        match ty {
            TyTemplate::Null => Ty::Null,
            TyTemplate::Bool => Ty::Bool,
            TyTemplate::Int => Ty::Int,
            TyTemplate::Float => Ty::Float,
            TyTemplate::String => Ty::String,
            TyTemplate::Uint8Array => Ty::Bytes,
            TyTemplate::Bigint => Ty::Bigint,
            TyTemplate::Literal(lit, _) => Ty::Literal(lit_of(lit)),
            TyTemplate::Class(qtn, _args) => match unsafe { resolve(pkg, qtn, Want::Class) } {
                Some(obj) => unsafe { self.class_obj(obj.cast()) },
                None => Ty::Erased,
            },
            TyTemplate::Enum(qtn) => match unsafe { resolve(pkg, qtn, Want::Enum) } {
                Some(obj) => unsafe { self.enum_obj(obj.cast()) },
                None => Ty::Erased,
            },
            TyTemplate::List(inner) => Ty::List(Box::new(unsafe { self.template(inner, pkg) })),
            TyTemplate::Map { key, value } => Ty::Map(
                Box::new(unsafe { self.template(key, pkg) }),
                Box::new(unsafe { self.template(value, pkg) }),
            ),
            TyTemplate::Tuple(items) => Ty::Tuple(
                items
                    .iter()
                    .map(|t| unsafe { self.template(t, pkg) })
                    .collect(),
            ),
            TyTemplate::Union(members) => {
                let tys: Vec<Ty> = members
                    .iter()
                    .map(|t| unsafe { self.template(t, pkg) })
                    .collect();
                flatten(tys)
            }
            TyTemplate::Unknown => Ty::Unknown,
            TyTemplate::Never => Ty::Never,
            // TODO(track A): function, future, interface, enum-variant fields.
            _ => Ty::Erased,
        }
    }

    unsafe fn class_head(&mut self, head: TypeHead) -> Ty {
        unsafe { self.class_obj(head.declaration.cast()) }
    }

    unsafe fn enum_head(&mut self, head: TypeHead) -> Ty {
        let layout = unsafe { (*head.declaration.addr().as_ptr().cast::<ObjectHeader>()).layout };
        if layout != ObjectLayout::Enum {
            return Ty::Erased;
        }
        unsafe { self.enum_obj(head.declaration.cast()) }
    }

    unsafe fn class_obj(&mut self, class: ThinPtr<ClassObject>) -> Ty {
        let key = class.addr().as_ptr() as usize;
        if let Some(&id) = self.by_class.get(&key) {
            return self.class_ty(id);
        }
        let c = unsafe { class.as_ref() };
        let name = c.name().to_string();
        let qualified_name = qualified(c.package().as_ref(), c.namespace_path().as_deref(), &name);
        let opaque = c.kind().contains(bex2_heap_types::ClassKind::RUST)
            || c.fields().iter().any(|f| f.name.starts_with('_'));
        let id = self.types.len() as TypeId;
        self.types.push(TypeDef {
            name,
            qualified_name,
            kind: if opaque {
                TypeKind::Opaque
            } else {
                TypeKind::Class { fields: Vec::new() }
            },
            type_params: u32::from(*c.type_args()),
            runtime: RuntimeType::Class(class),
        });
        self.by_class.insert(key, id);
        if !opaque {
            self.pending.push((id, class));
        }
        self.class_ty(id)
    }

    fn class_ty(&self, id: TypeId) -> Ty {
        match self.types[id as usize].kind {
            TypeKind::Opaque => Ty::Opaque(id),
            _ => Ty::Class(id),
        }
    }

    unsafe fn enum_obj(&mut self, en: ThinPtr<EnumObject>) -> Ty {
        let key = en.addr().as_ptr() as usize;
        if let Some(&id) = self.by_enum.get(&key) {
            return Ty::Enum(id);
        }
        let e = unsafe { en.as_ref() };
        let name = e.name().to_string();
        let qualified_name = qualified(e.package().as_ref(), e.namespace_path().as_deref(), &name);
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

    fn finish_pending(&mut self) {
        while let Some((id, class)) = self.pending.pop() {
            let c = unsafe { class.as_ref() };
            let pkg = *c.package();
            let fields = c
                .fields()
                .iter()
                .map(|f| Field {
                    name: f.name.to_string(),
                    ty: unsafe { self.template(&f.ty, pkg) },
                })
                .collect();
            self.types[id as usize].kind = TypeKind::Class { fields };
        }
    }
}

fn lit_of(lit: &Literal) -> Lit {
    match lit {
        Literal::Int(i) => Lit::Int(*i),
        Literal::Bigint(b) => Lit::Bigint(b.to_string()),
        Literal::Float(f) => Lit::Float(f.clone()),
        Literal::String(s) => Lit::String(s.clone()),
        Literal::Bool(b) => Lit::Bool(*b),
    }
}

/// The flat form of a union (README, "Unions and optionals").
pub fn flatten(members: Vec<Ty>) -> Ty {
    fn collect(t: Ty, out: &mut Vec<Ty>, nullable: &mut bool) {
        match t {
            Ty::Null => *nullable = true,
            Ty::Optional(inner) => {
                *nullable = true;
                collect(*inner, out, nullable);
            }
            Ty::Union(ms) => {
                for m in ms {
                    collect(m, out, nullable);
                }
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
        collect(m, &mut out, &mut nullable);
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

fn qualified(pkg: Option<&ThinPtr<PackageObject>>, ns: Option<&str>, name: &str) -> String {
    let mut out = String::new();
    if let Some(p) = pkg {
        let p = unsafe { p.as_ref() };
        let pkg_name: &str = &p.claimed_name;
        if pkg_name == "baml" {
            out.push_str("baml.");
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

#[derive(Clone, Copy)]
enum Want {
    Class,
    Enum,
}

/// Finds a class or enum by qualified name in `owner` and its dependencies
/// (the lookup `bex2_runtime::json` does for field types).
unsafe fn resolve(
    owner: Option<ThinPtr<PackageObject>>,
    qtn: &baml_type::TypeName,
    want: Want,
) -> Option<ThinPtr<Object>> {
    let owner = owner?;
    let target_pkg = qtn.package().as_str();
    let target_ns = qtn
        .namespace()
        .iter()
        .map(baml_type::Name::as_str)
        .collect::<Vec<_>>()
        .join(".");
    let target_name = qtn.name().as_str();
    let search = |pkg: &PackageObject| -> Option<ThinPtr<Object>> {
        if &*pkg.claimed_name != target_pkg {
            return None;
        }
        match want {
            Want::Class => unsafe { pkg.classes.as_slice_unchecked() }
                .iter()
                .find(|(l, _)| &*l.name == target_name && *l.namespace == *target_ns)
                .map(|(_, c)| unsafe { c.cast() }),
            Want::Enum => unsafe { pkg.enums.as_slice_unchecked() }
                .iter()
                .find(|(l, _)| &*l.name == target_name && *l.namespace == *target_ns)
                .map(|(_, e)| unsafe { e.cast() }),
        }
    };
    let root = unsafe { owner.as_ref() };
    if let Some(found) = search(&root) {
        return Some(found);
    }
    for edge in unsafe { root.dependencies.as_slice_unchecked() } {
        let layout = unsafe { (*edge.target.addr().as_ptr().cast::<ObjectHeader>()).layout };
        if layout == ObjectLayout::Package {
            let dep = unsafe { edge.target.cast::<PackageObject>().as_ref() };
            if let Some(found) = search(&dep) {
                return Some(found);
            }
        }
    }
    None
}
