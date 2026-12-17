//! Pass 1: Lower `(&BcuModule, &[&BcuMeta])` into a resolved [`RustWorkspacePlan`].
//!
//! All semantic decisions — crate grouping, module/type path resolution, owned-struct
//! eligibility, 2x2 (`async` x `gc`) calling modes, `throws` error shapes, visible
//! `Panic` classes, and collision-free C symbol names — happen here once and are
//! shared by all emitters (`common_bindings`, `bindings_<crate>`, `glue_<crate>`,
//! and `crates/<crate>` scaffolds).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use baml_base::{LangPackage, Name, RustDirective};
use baml_bcu::{
    BcuMeta, BcuModule, ExportedClassBody, ExportedType, FuncKey, LocalClassDecl, LocalTypeDecl,
    LocalTypeDef, RustFnMeta, TypeDefId, TypeDefRef, mangle_class_symbol, mangle_enum_symbol,
    mangle_package_id, mangle_rust_free_fn, mangle_rust_method,
    mir::{MirFunctionKind, RuntimeSignature, TyTemplate},
};
use baml_type::{
    Head, QualifiedTypeName, Ty, WireName,
    wire::{DepSlot, Digest, Locator},
};

use crate::{
    CodegenError, CodegenOptions,
    ident::{cargo_slug, to_pascal_case},
};

/// Default crate name when `rust "<crate>"` is omitted.
pub const DEFAULT_CRATE_NAME: &str = "default";

/// Canonical Rust module + item path inside `common_bindings` / `bindings_<crate>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypePath {
    /// Module path segments from crate root (empty for root-level items).
    pub modules: Vec<String>,
    /// Type name (e.g. `Point`, `Counter`, `Color`).
    pub name: String,
}

impl TypePath {
    pub fn new(modules: Vec<String>, name: String) -> Self {
        Self { modules, name }
    }

    pub fn display_dotted(&self) -> String {
        if self.modules.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.modules.join("."), self.name)
        }
    }
}

/// A single compile-time literal value represented in Rust bindings (`NB-88`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlannedLiteral {
    Str(String),
    Int(i64),
    Bool(bool),
}

/// Resolved BAML type used by all emitters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlannedTy {
    Int,
    Float,
    Bool,
    Null,
    Never,
    String,
    Uint8Array,
    Bigint,
    /// Owned `baml.json` value (`baml_native_rt::Json`).
    Json,
    Enum {
        path: TypePath,
        /// Linker-resolved `__baml_enum_*` descriptor symbol for this enum.
        symbol_name: String,
    },
    /// Generated Rust enum for a BAML literal union (e.g. `"tar.gz" | "zip"`, `NB-88`).
    LiteralEnum(TypePath),
    /// Generated zero-sized unit struct for a single BAML literal (e.g. `"v1"`, `NB-88`).
    LiteralUnit(TypePath),
    /// Generated Rust enum for a distinguishable concrete union (e.g. `int | string`).
    ConcreteUnion {
        path: TypePath,
        /// The `rust class`es its members hold, as in `Class`.
        owned_rust_class_params: Vec<TypePath>,
        owned_rust_class_symbols: Vec<String>,
        owned_rust_class_crate: Option<String>,
    },
    Class {
        path: TypePath,
        is_rust_class: bool,
        has_owned: bool,
        /// Owning crate name when `is_rust_class` is `true` for a local `rust class`.
        rust_class_crate: Option<String>,
        /// Same-crate `rust class` generic parameters on `C::Owned<...>` (empty for plain classes).
        owned_rust_class_params: Vec<TypePath>,
        /// Parallel linker-resolved `__baml_class_*` symbols for `owned_rust_class_params`.
        owned_rust_class_symbols: Vec<String>,
        /// Owning crate name when `owned_rust_class_params` is non-empty.
        owned_rust_class_crate: Option<String>,
        /// Linker-resolved `__baml_class_*` descriptor symbol for this class.
        symbol_name: String,
    },
    List(Box<PlannedTy>),
    Map {
        key: Box<PlannedTy>,
        value: Box<PlannedTy>,
    },
    Tuple(Vec<PlannedTy>),
    Option(Box<PlannedTy>),
    TypeHandle,
    Func {
        params: Vec<PlannedTy>,
        ret: Box<PlannedTy>,
    },
    Any,
}

impl PlannedTy {
    /// Whether this type has an owned Rust representation (no GC handles).
    pub fn has_owned(&self) -> bool {
        match self {
            Self::Int
            | Self::Float
            | Self::Bool
            | Self::Null
            | Self::Never
            | Self::String
            | Self::Uint8Array
            | Self::Bigint
            | Self::Json
            | Self::Enum { .. }
            | Self::LiteralEnum(_)
            | Self::LiteralUnit(_) => true,
            Self::ConcreteUnion {
                owned_rust_class_params,
                ..
            } => owned_rust_class_params.is_empty(),
            Self::Class { has_owned, .. } => *has_owned,
            Self::List(inner) | Self::Option(inner) => inner.has_owned(),
            Self::Map { key, value } => key.has_owned() && value.has_owned(),
            Self::Tuple(elems) => elems.iter().all(Self::has_owned),
            Self::TypeHandle | Self::Func { .. } | Self::Any => false,
        }
    }

    /// Whether this type has an owned Rust representation inside `crate_name`
    /// (treating `rust class`es owned by `crate_name`, and plain classes whose
    /// fields only depend on `rust class`es owned by `crate_name`, as owned-eligible).
    pub fn has_owned_in_crate(&self, crate_name: &str) -> bool {
        match self {
            Self::Int
            | Self::Float
            | Self::Bool
            | Self::Null
            | Self::Never
            | Self::String
            | Self::Uint8Array
            | Self::Bigint
            | Self::Json
            | Self::Enum { .. }
            | Self::LiteralEnum(_)
            | Self::LiteralUnit(_) => true,
            Self::ConcreteUnion {
                owned_rust_class_params,
                owned_rust_class_crate,
                ..
            } => {
                owned_rust_class_params.is_empty()
                    || owned_rust_class_crate.as_deref() == Some(crate_name)
            }
            Self::Class {
                has_owned,
                is_rust_class,
                rust_class_crate,
                owned_rust_class_crate,
                ..
            } => {
                *has_owned
                    || (*is_rust_class && rust_class_crate.as_deref() == Some(crate_name))
                    || owned_rust_class_crate.as_deref() == Some(crate_name)
            }
            Self::List(inner) | Self::Option(inner) => inner.has_owned_in_crate(crate_name),
            Self::Map { key, value } => {
                key.has_owned_in_crate(crate_name) && value.has_owned_in_crate(crate_name)
            }
            Self::Tuple(elems) => elems.iter().all(|e| e.has_owned_in_crate(crate_name)),
            Self::TypeHandle | Self::Func { .. } | Self::Any => false,
        }
    }

    /// The `rust class`es the owned form of this class or union is generic
    /// over, with their symbols; `None` when it is not generic.
    pub(crate) fn rust_class_params(&self) -> Option<(&[TypePath], &[String])> {
        match self {
            Self::Class {
                owned_rust_class_params: params,
                owned_rust_class_symbols: symbols,
                ..
            }
            | Self::ConcreteUnion {
                owned_rust_class_params: params,
                owned_rust_class_symbols: symbols,
                ..
            } if !params.is_empty() => Some((params, symbols)),
            _ => None,
        }
    }

    /// Whether this type can pass directly across a bare scalar `extern "C"` boundary
    /// without `BamlCtx` or `RawVal` marshaling.
    pub fn is_ffi_scalar(&self) -> bool {
        matches!(self, Self::Int | Self::Float | Self::Bool | Self::Null)
    }

    /// Whether this type is passed as a scalar (unrooted) even in `//rust:gc` mode.
    pub fn is_gc_scalar(&self) -> bool {
        matches!(
            self,
            Self::Int
                | Self::Float
                | Self::Bool
                | Self::Null
                | Self::Never
                | Self::Enum { .. }
                | Self::LiteralEnum(_)
                | Self::LiteralUnit(_)
        )
    }

    /// Short `PascalCase` label used for error enum variant names.
    pub fn variant_short_name(&self) -> String {
        match self {
            Self::Int => "Int".into(),
            Self::Float => "Float".into(),
            Self::Bool => "Bool".into(),
            Self::Null => "Null".into(),
            Self::Never => "Never".into(),
            Self::String => "String".into(),
            Self::Uint8Array => "Bytes".into(),
            Self::Bigint => "Bigint".into(),
            Self::Json => "Json".into(),
            Self::Enum { path: p, .. }
            | Self::LiteralEnum(p)
            | Self::LiteralUnit(p)
            | Self::ConcreteUnion { path: p, .. }
            | Self::Class { path: p, .. } => to_pascal_case(&p.name),
            Self::List(_) => "List".into(),
            Self::Map { .. } => "Map".into(),
            Self::Tuple(_) => "Tuple".into(),
            Self::Option(inner) => format!("Opt{}", inner.variant_short_name()),
            Self::TypeHandle => "Type".into(),
            Self::Func { .. } => "Func".into(),
            Self::Any => "Dynamic".into(),
        }
    }

    /// Qualified `PascalCase` fallback name used when two error variants share a short name.
    pub fn variant_qualified_name(&self) -> String {
        match self {
            Self::Enum { path: p, .. }
            | Self::LiteralEnum(p)
            | Self::LiteralUnit(p)
            | Self::ConcreteUnion { path: p, .. }
            | Self::Class { path: p, .. } => {
                let mut parts: Vec<String> = p.modules.iter().map(|m| to_pascal_case(m)).collect();
                parts.push(to_pascal_case(&p.name));
                parts.join("")
            }
            _ => self.variant_short_name(),
        }
    }
}

/// One field of a generated `C::Owned` struct.
#[derive(Debug, Clone)]
pub struct OwnedField {
    pub name: String,
    pub ty: PlannedTy,
    /// Whether the field is a `Box`: its type holds the class itself, other
    /// than in a list or map.
    pub boxed: bool,
}

/// Type definition emitted into `common_bindings`.
#[derive(Debug, Clone)]
pub enum PlannedTypeDef {
    Class {
        path: TypePath,
        /// Linker-resolved `__baml_class_*` descriptor pointer symbol from `baml_bcu::mangle`.
        symbol_name: String,
        is_rust_class: bool,
        is_panic: bool,
        /// `Some(fields)` iff `C::Owned` should be generated (either plain or generic over `owned_rust_class_params`).
        owned_fields: Option<Vec<OwnedField>>,
        /// Same-crate `rust class` generic parameters on `C::Owned<...>` (empty for non-generic `C::Owned`).
        owned_rust_class_params: Vec<TypePath>,
        /// `Some(fields)` for every non-`rust`, non-generic class so a safe
        /// `C::alloc(gc, ...)` builder and `C::Fields`/`C::SetFields` are generated.
        alloc_fields: Option<Vec<(String, PlannedTy)>>,
    },
    Enum {
        path: TypePath,
        /// Linker-resolved `__baml_enum_*` descriptor pointer symbol from `baml_bcu::mangle`.
        symbol_name: String,
        /// Human-readable dotted `namespace.name` for panic messages.
        runtime_name: String,
        variants: Vec<String>,
    },
    /// Generated Rust enum for a BAML literal union (`NB-88`).
    LiteralEnum {
        path: TypePath,
        runtime_name: String,
        variants: Vec<(String, PlannedLiteral)>,
    },
    /// Generated zero-sized unit struct for a single BAML literal (`NB-88`).
    LiteralUnit {
        path: TypePath,
        runtime_name: String,
        value: PlannedLiteral,
    },
    /// Generated Rust enum for a runtime-distinguishable concrete union (e.g. `int | string`).
    ConcreteUnion {
        path: TypePath,
        runtime_name: String,
        variants: Vec<(String, PlannedTy)>,
        /// As in `Class`.
        owned_rust_class_params: Vec<TypePath>,
    },
}

impl PlannedTypeDef {
    pub const fn path(&self) -> &TypePath {
        match self {
            Self::Class { path, .. }
            | Self::Enum { path, .. }
            | Self::LiteralEnum { path, .. }
            | Self::LiteralUnit { path, .. }
            | Self::ConcreteUnion { path, .. } => path,
        }
    }
}

/// One variant of the generated `Panic<'s>` / `OwnedPanic` enums.
#[derive(Debug, Clone)]
pub struct PanicVariantPlan {
    pub variant_name: String,
    pub path: TypePath,
    pub has_owned: bool,
}

/// The 2x2 (`async` x `gc`) calling convention mode for a `rust function`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallMode {
    /// Default owned sync. `bare_scalar == true` means bare C call (no `BamlCtx`).
    OwnedSync { bare_scalar: bool },
    /// `//rust:async` (owned inputs & output, `impl Future + Send`).
    OwnedAsync,
    /// `//rust:gc` (`gc: &mut Gc<'s>`, rooted handles, `Result<R, ...>`).
    GcSync,
    /// `//rust:gc` + `//rust:async` (`cx: &mut AsyncCx<'s>`, `impl Future<Output = Result<R, ...>> + Send`).
    GcAsync,
}

impl CallMode {
    pub const fn is_gc(self) -> bool {
        matches!(self, Self::GcSync | Self::GcAsync)
    }

    pub const fn is_async(self) -> bool {
        matches!(self, Self::OwnedAsync | Self::GcAsync)
    }
}

/// One concrete variant in a generated multi-error enum (`throws E1 | E2`).
#[derive(Debug, Clone)]
pub struct ErrorVariantPlan {
    pub variant_name: String,
    pub ty: PlannedTy,
}

/// Resolved `throws` surface of a `rust function`.
#[derive(Debug, Clone)]
pub enum ThrowsPlan {
    /// `throws never` (or omitted).
    Never,
    /// Single concrete error type (`OwnedThrow<E>` / `GcThrow<'s, E>`).
    Single(PlannedTy),
    /// Generated per-function error enum (`<FnName>Error` / `<FnName>Error<'s>`).
    Union {
        enum_name: String,
        variants: Vec<ErrorVariantPlan>,
        has_dynamic: bool,
    },
}

/// One parameter of a planned `rust function` (excluding `self` on a `rust class`).
#[derive(Debug, Clone)]
pub struct PlannedParam {
    pub name: String,
    pub ty: PlannedTy,
}

/// Where a generated `Rust` trait lives (extensible for future `ImplMethod` support).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TraitOwner {
    /// Free functions in a BAML namespace (empty = crate root).
    Namespace(Vec<String>),
    /// Inherent methods on a class (plain class or `rust class`).
    Class { path: TypePath, is_rust_class: bool },
}

/// One planned `rust function` (free function or class method).
#[derive(Debug, Clone)]
pub struct PlannedRustFn {
    /// BAML function / method name.
    pub name: String,
    /// Human-readable dotted BAML path for `todo!("implement ...")` messages.
    pub display_path: String,
    /// Collision-free `extern "C"` symbol name from `baml_bcu::mangle`.
    pub symbol_name: String,
    /// Calling convention mode (2x2 `async` x `gc`).
    pub mode: CallMode,
    /// True iff this is an instance (`self`) method on a `rust class` (passes `&self`).
    pub is_rust_class_self_method: bool,
    /// True iff this is a static/instance method on a `rust class` whose non-GC return
    /// type is the enclosing `rust class` itself (returns `Self` in owned mode).
    pub returns_own_rust_class: bool,
    /// When `returns_own_rust_class` is true, the linker-resolved `__baml_class_*`
    /// symbol name of the enclosing `rust class` for `box_rust_class_by_class`.
    pub own_rust_class_symbol: Option<String>,
    /// In-scope generic type parameter names (passed as `Type<'s>` args under `//rust:gc`).
    pub type_param_names: Vec<String>,
    /// Regular parameters (for a plain class `self` method, `this` is param 0;
    /// for a `rust class` `self` method, `&self` is NOT in this vec).
    pub params: Vec<PlannedParam>,
    /// Return type.
    pub return_ty: PlannedTy,
    /// Resolved `throws` surface.
    pub throws: ThrowsPlan,
}

/// One generated `pub trait Rust` inside `bindings_<crate>`.
#[derive(Debug, Clone)]
pub struct TraitPlan {
    pub owner: TraitOwner,
    pub methods: Vec<PlannedRustFn>,
    /// Associated type names for same-crate `rust class`es (excluding `Self`)
    /// referenced in owned-mode methods of this trait (used in multi-crate mode).
    pub same_crate_rust_classes: BTreeMap<TypePath, String>,
}

/// Everything belonging to a single target crate (`"default"`, `"http"`, ...).
#[derive(Debug, Clone)]
pub struct CratePlan {
    pub crate_name: String,
    pub bindings_pkg_name: String,
    pub glue_pkg_name: String,
    pub user_pkg_name: String,
    pub needs_natives_struct: bool,
    pub rust_classes: Vec<TypePath>,
    pub traits: Vec<TraitPlan>,
}

/// Full resolved plan for generating a package's `baml_native/` workspace.
#[derive(Debug, Clone)]
pub struct RustWorkspacePlan {
    pub pkg_name: String,
    pub pkg_slug: String,
    /// `true` for first-party language packages (`"baml"`, `"ai"`, `"reflect"`).
    pub is_stdlib: bool,
    pub common_pkg_name: String,
    pub common_types: BTreeMap<TypePath, PlannedTypeDef>,
    pub panics: Vec<PanicVariantPlan>,
    pub crates: BTreeMap<String, CratePlan>,
}

/// Build a [`RustWorkspacePlan`] from a package's `.bcu` and its dependency `.bmeta`s.
pub fn build_plan(
    pkg_name: &str,
    bcu: &BcuModule,
    dep_metas: &[&BcuMeta],
    opts: &CodegenOptions,
) -> Result<RustWorkspacePlan, CodegenError> {
    if dep_metas.len() != bcu.dependencies.len() {
        return Err(CodegenError::DepMetaCountMismatch {
            expected: bcu.dependencies.len(),
            actual: dep_metas.len(),
        });
    }

    let mut planner = Planner::new(pkg_name, bcu, dep_metas, opts);
    planner.collect_all_types();
    planner.compute_owned_eligibility();
    planner.collect_panics();
    planner.collect_crates()?;
    if !planner.is_stdlib {
        planner.prune_common_types();
    }
    Ok(planner.finish())
}

/// A wire type head whose dependency slot has been resolved to a top-level
/// `dep_metas` index (`None` if unresolvable), making the type independent of
/// which dependency's slot table authored it.
type ResolvedWireName = QualifiedTypeName<Option<usize>>;

// ── Internal Planner ─────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum RawTypeInfo {
    LocalClass {
        path: TypePath,
        symbol_name: String,
        is_rust_class: bool,
        is_panic: bool,
        generic_param_count: u32,
        fields: Vec<(String, TyTemplate)>,
    },
    LocalEnum {
        path: TypePath,
        symbol_name: String,
        runtime_name: String,
        variants: Vec<String>,
    },
    ImportedClass {
        path: TypePath,
        symbol_name: String,
        dep_idx: usize,
        is_rust_class: bool,
        is_panic: bool,
        generic_param_count: usize,
        fields: Vec<(String, Ty<WireName>)>,
    },
    ImportedEnum {
        path: TypePath,
        symbol_name: String,
        runtime_name: String,
        variants: Vec<String>,
    },
}

struct Planner<'a> {
    pkg_name: &'a str,
    pkg_slug: String,
    pkg_symbol_id: String,
    is_stdlib: bool,
    bcu: &'a BcuModule,
    dep_metas: &'a [&'a BcuMeta],
    opts: &'a CodegenOptions,

    /// Dep slot (0-based into `dep_metas`) -> Rust module root prefix for that dep.
    dep_module_roots: Vec<Vec<String>>,
    /// Map `(dep_idx, nested_dep_slot)` -> index into `dep_metas` (when resolvable).
    nested_dep_map: HashMap<(usize, DepSlot), Option<usize>>,

    /// Canonical `TypePath` -> raw info (local + imported classes & enums).
    raw_types: BTreeMap<TypePath, RawTypeInfo>,
    /// Local nominal type paths (always retained when pruning `common_types`).
    local_type_paths: HashSet<TypePath>,
    /// Local `TypeDefId` -> `TypePath` (for classes & enums only).
    type_def_paths: HashMap<TypeDefId, TypePath>,
    /// `TypeDefId`s that resolve to `baml.json` (`baml.json.json`).
    json_type_defs: HashSet<TypeDefId>,
    /// Resolved `has_owned` flag per `TypePath` (classes with zero `rust class` fields).
    class_has_owned: HashMap<TypePath, bool>,
    /// For plain classes whose owned fields contain same-crate `rust class`es:
    /// `(sorted_rust_class_params, owning_crate_name)`.
    class_owned_rust_params: HashMap<TypePath, (Vec<TypePath>, Option<String>)>,
    /// Classes on a cycle that were taken to be owned before that was known.
    assumed_owned: BTreeSet<TypePath>,
    /// Classes on a cycle that turned out not to be owned.
    cycle_denied: HashSet<TypePath>,
    /// Resolved `is_rust_class` flag per `TypePath` (classes).
    class_is_rust: HashMap<TypePath, bool>,
    /// Owning crate name per local `rust class` `TypePath`.
    class_rust_crate: HashMap<TypePath, String>,
    /// Linker-resolved `__baml_class_*` symbol per class `TypePath`.
    class_symbol: HashMap<TypePath, String>,
    enum_symbol: HashMap<TypePath, String>,

    /// Finalized common type definitions.
    common_types: BTreeMap<TypePath, PlannedTypeDef>,
    /// BAML `type` alias names discovered for literal sets in `dep_metas` (`NB-88`).
    literal_alias_hints: HashMap<(Vec<String>, Vec<PlannedLiteral>), String>,
    /// Deduplicated generated literal enums / unit structs keyed by `(module_path, sorted_lits)`.
    literal_types: HashMap<(Vec<String>, Vec<PlannedLiteral>), TypePath>,
    /// Deduplicated generated concrete union enums keyed by `(module_path, members)`.
    concrete_union_types: HashMap<(Vec<String>, Vec<PlannedTy>), TypePath>,
    /// Finalized visible panic variants.
    panics: Vec<PanicVariantPlan>,
    /// Finalized per-crate plans.
    crates: BTreeMap<String, CratePlan>,
}

impl<'a> Planner<'a> {
    fn new(
        pkg_name: &'a str,
        bcu: &'a BcuModule,
        dep_metas: &'a [&'a BcuMeta],
        opts: &'a CodegenOptions,
    ) -> Self {
        let pkg_slug = cargo_slug(pkg_name);
        let pkg_symbol_id = mangle_package_id(opts.lang_package, &bcu.meta_digest);
        let is_stdlib =
            opts.lang_package.is_some() || matches!(pkg_name, "baml" | "ai" | "reflect");

        let dep_module_roots: Vec<Vec<String>> = bcu
            .dependencies
            .iter()
            .zip(dep_metas.iter())
            .map(|(loc, meta)| dep_root_modules(pkg_name, loc, meta))
            .collect();

        // Build lookup from `(dep_idx, nested_slot)` to top-level `dep_metas` index
        // by matching `Locator::Prelude`, then content `Digest`, falling back to
        // claimed package name for synthetic test fixtures.
        let mut by_prelude: HashMap<LangPackage, usize> = HashMap::new();
        let mut by_digest: HashMap<Digest, usize> = HashMap::new();
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for (idx, (loc, meta)) in bcu.dependencies.iter().zip(dep_metas.iter()).enumerate() {
            if let Locator::Prelude(lp) = loc {
                by_prelude.insert(*lp, idx);
            } else {
                by_digest.insert(meta.payload_digest(), idx);
                if let Some(d) = loc.digest() {
                    by_digest.entry(d).or_insert(idx);
                }
            }
            by_name.insert(dep_package_name(loc, meta), idx);
        }

        let mut nested_dep_map = HashMap::new();
        for (dep_idx, meta) in dep_metas.iter().enumerate() {
            nested_dep_map.insert((dep_idx, DepSlot::SELF), Some(dep_idx));
            for (slot_zero, loc) in meta.dependencies.iter().enumerate() {
                let slot = DepSlot(u32::try_from(slot_zero + 1).expect("dep slot fits u32"));
                let resolved = match loc {
                    Locator::Prelude(lp) => by_prelude.get(lp).copied(),
                    Locator::Direct { edge, digest } => by_digest
                        .get(digest)
                        .copied()
                        .or_else(|| by_name.get(edge.as_str()).copied()),
                    Locator::Transitive { digest } => by_digest.get(digest).copied(),
                };
                nested_dep_map.insert((dep_idx, slot), resolved);
            }
        }

        Self {
            pkg_name,
            pkg_slug,
            pkg_symbol_id,
            is_stdlib,
            bcu,
            dep_metas,
            opts,
            dep_module_roots,
            nested_dep_map,
            raw_types: BTreeMap::new(),
            local_type_paths: HashSet::new(),
            type_def_paths: HashMap::new(),
            json_type_defs: HashSet::new(),
            class_has_owned: HashMap::new(),
            class_owned_rust_params: HashMap::new(),
            assumed_owned: BTreeSet::new(),
            cycle_denied: HashSet::new(),
            class_is_rust: HashMap::new(),
            class_rust_crate: HashMap::new(),
            class_symbol: HashMap::new(),
            enum_symbol: HashMap::new(),
            common_types: BTreeMap::new(),
            literal_alias_hints: HashMap::new(),
            literal_types: HashMap::new(),
            concrete_union_types: HashMap::new(),
            panics: Vec::new(),
            crates: BTreeMap::new(),
        }
    }

    fn collect_all_types(&mut self) {
        // 1. All local nominal type definitions in `bcu.type_defs.locals()`.
        for (local_idx, def) in self.bcu.type_defs.locals().iter().enumerate() {
            let td_id = TypeDefId::new(u32::try_from(local_idx).expect("TypeDefId fits u32"));
            let path = local_type_path(def);
            let ns_strs: Vec<&str> = def.namespace.iter().map(Name::as_str).collect();
            let runtime_name = path.display_dotted();
            match &def.decl {
                LocalTypeDecl::Class(cls) => {
                    let is_rust_class = cls.rust.is_some();
                    let symbol_name =
                        mangle_class_symbol(&self.pkg_symbol_id, &ns_strs, def.name.as_str());
                    self.type_def_paths.insert(td_id, path.clone());
                    self.local_type_paths.insert(path.clone());
                    self.class_is_rust.insert(path.clone(), is_rust_class);
                    self.class_symbol.insert(path.clone(), symbol_name.clone());
                    if let Some(rust_cls) = &cls.rust {
                        let crate_name = rust_cls.crate_name.as_ref().map_or_else(
                            || DEFAULT_CRATE_NAME.to_string(),
                            |n| n.as_str().to_string(),
                        );
                        self.class_rust_crate.insert(path.clone(), crate_name);
                    }
                    let fields = cls
                        .fields
                        .iter()
                        .map(|f| (f.name.as_str().to_string(), f.template.clone()))
                        .collect();
                    self.raw_types.insert(
                        path.clone(),
                        RawTypeInfo::LocalClass {
                            path,
                            symbol_name,
                            is_rust_class,
                            is_panic: cls.is_panic,
                            generic_param_count: cls.generic_param_count,
                            fields,
                        },
                    );
                }
                LocalTypeDecl::Enum(enm) => {
                    let symbol_name =
                        mangle_enum_symbol(&self.pkg_symbol_id, &ns_strs, def.name.as_str());
                    self.enum_symbol.insert(path.clone(), symbol_name.clone());
                    self.type_def_paths.insert(td_id, path.clone());
                    self.local_type_paths.insert(path.clone());
                    let variants = enm
                        .variants
                        .iter()
                        .map(|v| v.name.as_str().to_string())
                        .collect();
                    self.raw_types.insert(
                        path.clone(),
                        RawTypeInfo::LocalEnum {
                            path,
                            symbol_name,
                            runtime_name,
                            variants,
                        },
                    );
                }
                LocalTypeDecl::RecursiveTypeAlias { .. } => {
                    if !self.is_stdlib
                        && self.pkg_name == "baml"
                        && def.name.as_str() == "json"
                        && (ns_strs.is_empty() || ns_strs == ["json"])
                    {
                        self.json_type_defs.insert(td_id);
                    }
                }
                LocalTypeDecl::Interface(_) => {}
            }
        }

        // 2. All imported types from `dep_metas` (including every visible `is_panic` class)
        //    and map every `bcu.type_defs.imports()` `TypeDefId` to its `TypePath`.
        for (dep_idx, meta) in self.dep_metas.iter().enumerate() {
            let dep_symbol_id = match &self.bcu.dependencies[dep_idx] {
                Locator::Prelude(lp) => mangle_package_id(Some(*lp), &[0; 32]),
                Locator::Direct { .. } | Locator::Transitive { .. } => {
                    mangle_package_id(None, &meta.payload_digest())
                }
            };
            for (ns, items) in &meta.rows.types {
                let ns_strs: Vec<&str> = ns.iter().map(Name::as_str).collect();
                for (name, exported) in items {
                    let path = self.imported_type_path(dep_idx, ns, name);
                    let runtime_name = dotted_ns_name(ns, name);
                    match exported {
                        ExportedType::Class {
                            body,
                            generic_params,
                            is_panic,
                            ..
                        } => {
                            let is_rust_class = matches!(body, ExportedClassBody::RustType(_));
                            let symbol_name =
                                mangle_class_symbol(&dep_symbol_id, &ns_strs, name.as_str());
                            self.class_is_rust.insert(path.clone(), is_rust_class);
                            self.class_symbol.insert(path.clone(), symbol_name.clone());
                            let fields = match body {
                                ExportedClassBody::Fields(fields) => fields
                                    .iter()
                                    .map(|(fname, ty, _)| (fname.as_str().to_string(), ty.clone()))
                                    .collect(),
                                ExportedClassBody::RustType(_) => Vec::new(),
                            };
                            self.raw_types.insert(
                                path.clone(),
                                RawTypeInfo::ImportedClass {
                                    path,
                                    symbol_name,
                                    dep_idx,
                                    is_rust_class,
                                    is_panic: *is_panic,
                                    generic_param_count: generic_params.len(),
                                    fields,
                                },
                            );
                        }
                        ExportedType::Enum { variants, .. } => {
                            let symbol_name =
                                mangle_enum_symbol(&dep_symbol_id, &ns_strs, name.as_str());
                            self.enum_symbol.insert(path.clone(), symbol_name.clone());
                            let variants =
                                variants.iter().map(|v| v.as_str().to_string()).collect();
                            self.raw_types.insert(
                                path.clone(),
                                RawTypeInfo::ImportedEnum {
                                    path,
                                    symbol_name,
                                    runtime_name,
                                    variants,
                                },
                            );
                        }
                        ExportedType::TypeAlias { resolved, .. } => {
                            if let Some((lits, false)) = extract_literal_set_from_wire_ty(resolved)
                            {
                                let key = canonical_literal_key(&lits);
                                self.literal_alias_hints
                                    .entry((path.modules, key))
                                    .or_insert_with(|| path.name);
                            }
                        }
                        ExportedType::Interface { .. } => {}
                    }
                }
            }
        }

        // Map imported `TypeDefId`s in `bcu.type_defs.imports()` -> `TypePath` (and detect `baml.json`).
        let local_len = self.bcu.type_defs.local_len();
        for (imp_idx, imp_ref) in self.bcu.type_defs.imports().iter().enumerate() {
            let td_id =
                TypeDefId::new(u32::try_from(local_len + imp_idx).expect("TypeDefId fits u32"));
            if !self.is_stdlib && self.is_baml_json_type_def_ref(imp_ref) {
                self.json_type_defs.insert(td_id);
            }
            if let Some(path) = self.resolve_type_def_ref(imp_ref) {
                self.type_def_paths.insert(td_id, path);
            }
        }
    }

    fn is_baml_dep(&self, dep_idx: usize) -> bool {
        self.bcu.dependencies.get(dep_idx).is_some_and(|loc| {
            matches!(loc, Locator::Prelude(LangPackage::Baml))
                || dep_package_name(loc, self.dep_metas[dep_idx]) == "baml"
        })
    }

    fn is_baml_json_type_def_ref(&self, imp_ref: &TypeDefRef) -> bool {
        let wire = &imp_ref.0;
        if !is_json_wire_path(wire) {
            return false;
        }
        let slot = *wire.key();
        if slot == DepSlot::SELF {
            return self.pkg_name == "baml";
        }
        (slot.0 as usize)
            .checked_sub(1)
            .is_some_and(|dep_idx| self.is_baml_dep(dep_idx))
    }

    fn is_baml_json_resolved_name(&self, head: &ResolvedWireName) -> bool {
        is_json_wire_path(head)
            && head
                .key()
                .is_some_and(|target_dep| self.is_baml_dep(target_dep))
    }

    fn resolve_type_def_ref(&self, imp_ref: &TypeDefRef) -> Option<TypePath> {
        let wire = &imp_ref.0;
        let slot = *wire.key();
        if slot == DepSlot::SELF {
            return Some(TypePath::new(
                wire.namespace()
                    .iter()
                    .map(|n| n.as_str().to_string())
                    .collect(),
                wire.name().as_str().to_string(),
            ));
        }
        let dep_idx = (slot.0 as usize).checked_sub(1)?;
        if dep_idx >= self.dep_metas.len() {
            return None;
        }
        Some(self.imported_type_path(dep_idx, wire.namespace(), wire.name()))
    }

    fn imported_type_path(&self, dep_idx: usize, ns: &[Name], name: &Name) -> TypePath {
        let mut modules = self.dep_module_roots[dep_idx].clone();
        modules.extend(ns.iter().map(|n| n.as_str().to_string()));
        TypePath::new(modules, name.as_str().to_string())
    }

    fn resolve_resolved_name(&self, head: &ResolvedWireName) -> Option<TypePath> {
        let target_dep = (*head.key())?;
        Some(self.imported_type_path(target_dep, head.namespace(), head.name()))
    }

    fn resolve_wire_ty(&self, owner_dep_idx: usize, ty: &Ty<WireName>) -> Ty<ResolvedWireName> {
        ty.map_heads(&mut |wire| {
            let target_dep = self
                .nested_dep_map
                .get(&(owner_dep_idx, *wire.key()))
                .copied()
                .flatten();
            QualifiedTypeName::qualified(target_dep, wire.namespace().clone(), wire.name().clone())
        })
    }

    fn expand_wire_ty(&self, owner_dep_idx: usize, ty: &Ty<WireName>) -> Ty<ResolvedWireName> {
        fn expand_alias(
            planner: &Planner<'_>,
            head: &ResolvedWireName,
            expanded_args: &[Ty<ResolvedWireName>],
            active: &mut Vec<(ResolvedWireName, bool)>,
        ) -> Option<Ty<ResolvedWireName>> {
            if expanded_args.is_empty() && planner.is_baml_json_resolved_name(head) {
                return None;
            }
            if let Some((_, hit_cycle)) = active.iter_mut().find(|(h, _)| h == head) {
                *hit_cycle = true;
                return None;
            }
            let target_dep = (*head.key())?;
            let ExportedType::TypeAlias {
                generic_params,
                resolved,
                ..
            } = planner
                .dep_metas
                .get(target_dep)?
                .rows
                .types
                .get(head.namespace())?
                .get(head.name())?
            else {
                return None;
            };
            if generic_params.len() != expanded_args.len() {
                return None;
            }
            let body = planner.resolve_wire_ty(target_dep, resolved);
            let instantiated = if expanded_args.is_empty() {
                body
            } else {
                baml_type::substitute_params(&body, generic_params, expanded_args)
            };
            active.push((head.clone(), false));
            let out = expand(planner, &instantiated, active);
            let (_, hit_cycle) = active.pop().expect("active stack balanced");
            if hit_cycle {
                let mut still_references_head = false;
                out.visit_heads(&mut |h| still_references_head |= h == head);
                if still_references_head {
                    return None;
                }
            }
            Some(out)
        }

        fn expand(
            planner: &Planner<'_>,
            ty: &Ty<ResolvedWireName>,
            active: &mut Vec<(ResolvedWireName, bool)>,
        ) -> Ty<ResolvedWireName> {
            match ty {
                Ty::TypeAlias(head) => expand_alias(planner, head, &[], active)
                    .unwrap_or_else(|| Ty::TypeAlias(head.clone())),
                Ty::GenericTypeAlias(head, args) => {
                    let expanded_args: Box<[_]> = args
                        .iter()
                        .map(|arg| expand(planner, arg, active))
                        .collect();
                    expand_alias(planner, head, &expanded_args, active)
                        .unwrap_or_else(|| Ty::GenericTypeAlias(head.clone(), expanded_args))
                }
                Ty::Union(members) => {
                    let mut flat = Vec::with_capacity(members.len());
                    let mut push = |ty| {
                        if !matches!(ty, Ty::Never) && !flat.contains(&ty) {
                            flat.push(ty);
                        }
                    };
                    for member in members {
                        match expand(planner, member, active) {
                            Ty::Union(inner) => {
                                for m in inner {
                                    push(m);
                                }
                            }
                            other => push(other),
                        }
                    }
                    match flat.len() {
                        0 => Ty::Never,
                        1 => flat.swap_remove(0),
                        _ => Ty::Union(flat.into_boxed_slice()),
                    }
                }
                _ => ty.map_children(&mut |child| expand(planner, child, active)),
            }
        }

        let resolved = self.resolve_wire_ty(owner_dep_idx, ty);
        expand(self, &resolved, &mut Vec::new())
    }

    /// Compute owned eligibility for every class. Plain classes whose
    /// fields reference only owned types plus same-crate `rust class`es produce
    /// generic `C::Owned<Arc<R0>, ...>` structs.
    ///
    /// A class on a cycle is first assumed to be owned without parameters. If
    /// that turns out wrong, what was computed from it may be wrong too, so
    /// everything is computed again with the class non-owned.
    fn compute_owned_eligibility(&mut self) {
        let all_paths: Vec<TypePath> = self.raw_types.keys().cloned().collect();
        loop {
            for path in &all_paths {
                self.compute_class_owned_info(path, &mut HashSet::new());
            }
            let wrong: Vec<TypePath> = std::mem::take(&mut self.assumed_owned)
                .into_iter()
                .filter(|p| !self.class_has_owned[p])
                .collect();
            if wrong.is_empty() {
                break;
            }
            self.cycle_denied.extend(wrong);
            self.class_has_owned.clear();
            self.class_owned_rust_params.clear();
        }

        // Now materialize `common_types` with resolved `PlannedTy` fields.
        let raw_snapshot: Vec<RawTypeInfo> = self.raw_types.values().cloned().collect();
        for info in raw_snapshot {
            match info {
                RawTypeInfo::LocalClass {
                    path,
                    symbol_name,
                    is_rust_class,
                    is_panic,
                    generic_param_count,
                    fields,
                } => {
                    let has_owned = self.class_has_owned.get(&path).copied().unwrap_or(false);
                    let owned_rust_class_params = self
                        .class_owned_rust_params
                        .get(&path)
                        .map(|(p, _)| p.clone())
                        .unwrap_or_default();
                    let lowered_fields: Option<Vec<(String, PlannedTy)>> =
                        if !is_rust_class && generic_param_count == 0 {
                            Some(
                                fields
                                    .iter()
                                    .map(|(fname, tmpl)| {
                                        let ty = self.lower_template(tmpl, &path.modules, fname);
                                        (fname.clone(), ty)
                                    })
                                    .collect(),
                            )
                        } else {
                            None
                        };
                    let owned_fields = if has_owned || !owned_rust_class_params.is_empty() {
                        lowered_fields.as_deref().map(owned_fields)
                    } else {
                        None
                    };
                    self.common_types.insert(
                        path.clone(),
                        PlannedTypeDef::Class {
                            path,
                            symbol_name,
                            is_rust_class,
                            is_panic,
                            owned_fields,
                            owned_rust_class_params,
                            alloc_fields: lowered_fields,
                        },
                    );
                }
                RawTypeInfo::ImportedClass {
                    path,
                    symbol_name,
                    dep_idx,
                    is_rust_class,
                    is_panic,
                    generic_param_count,
                    fields,
                } => {
                    let has_owned = self.class_has_owned.get(&path).copied().unwrap_or(false);
                    let lowered_fields: Option<Vec<(String, PlannedTy)>> =
                        if !is_rust_class && generic_param_count == 0 {
                            Some(
                                fields
                                    .iter()
                                    .map(|(fname, ty)| {
                                        let lowered =
                                            self.lower_wire_ty(dep_idx, ty, &path.modules, fname);
                                        (fname.clone(), lowered)
                                    })
                                    .collect(),
                            )
                        } else {
                            None
                        };
                    let owned_fields = if has_owned {
                        lowered_fields.as_deref().map(owned_fields)
                    } else {
                        None
                    };
                    self.common_types.insert(
                        path.clone(),
                        PlannedTypeDef::Class {
                            path,
                            symbol_name,
                            is_rust_class,
                            is_panic,
                            owned_fields,
                            owned_rust_class_params: Vec::new(),
                            alloc_fields: lowered_fields,
                        },
                    );
                }
                RawTypeInfo::LocalEnum {
                    path,
                    symbol_name,
                    runtime_name,
                    variants,
                }
                | RawTypeInfo::ImportedEnum {
                    path,
                    symbol_name,
                    runtime_name,
                    variants,
                } => {
                    self.common_types.insert(
                        path.clone(),
                        PlannedTypeDef::Enum {
                            path,
                            symbol_name,
                            runtime_name,
                            variants,
                        },
                    );
                }
            }
        }
        self.box_recursive_fields();
    }

    /// Boxes each field of an owned struct that would make the struct hold itself.
    fn box_recursive_fields(&mut self) {
        let mut boxed = vec![];
        for (path, def) in &self.common_types {
            let PlannedTypeDef::Class {
                owned_fields: Some(fields),
                ..
            } = def
            else {
                continue;
            };
            for (i, f) in fields.iter().enumerate() {
                if self.holds_by_value(&f.ty, path, &mut HashSet::new()) {
                    boxed.push((path.clone(), i));
                }
            }
        }
        for (path, i) in boxed {
            if let Some(PlannedTypeDef::Class {
                owned_fields: Some(fields),
                ..
            }) = self.common_types.get_mut(&path)
            {
                fields[i].boxed = true;
            }
        }
    }

    /// Whether the owned form of `ty` holds one of `target` with no list or
    /// map between them.
    fn holds_by_value(
        &self,
        ty: &PlannedTy,
        target: &TypePath,
        seen: &mut HashSet<TypePath>,
    ) -> bool {
        match ty {
            PlannedTy::Option(inner) => self.holds_by_value(inner, target, seen),
            PlannedTy::Tuple(elems) => elems.iter().any(|e| self.holds_by_value(e, target, seen)),
            PlannedTy::Class { path, .. } | PlannedTy::ConcreteUnion { path, .. } => {
                path == target
                    || seen.insert(path.clone())
                        && match self.common_types.get(path) {
                            Some(PlannedTypeDef::Class {
                                owned_fields: Some(fields),
                                ..
                            }) => fields
                                .iter()
                                .any(|f| self.holds_by_value(&f.ty, target, seen)),
                            Some(PlannedTypeDef::ConcreteUnion { variants, .. }) => variants
                                .iter()
                                .any(|(_, v)| self.holds_by_value(v, target, seen)),
                            _ => false,
                        }
            }
            _ => false,
        }
    }

    /// Computes owned eligibility for a class `path`, returning `Some(rust_classes)`
    /// if the class is owned-eligible (with `rust_classes` empty for plain `Owned`,
    /// or non-empty for generic `Owned<Arc<R0>, ...>` when all `rust_classes` are
    /// local to one crate).
    fn compute_class_owned_info(
        &mut self,
        path: &TypePath,
        visiting: &mut HashSet<TypePath>,
    ) -> Option<BTreeSet<TypePath>> {
        if let Some(&cached) = self.class_has_owned.get(path) {
            if cached {
                return Some(BTreeSet::new());
            }
            if let Some((params, Some(_))) = self.class_owned_rust_params.get(path)
                && !params.is_empty()
            {
                return Some(params.iter().cloned().collect());
            }
            return None;
        }
        if !visiting.insert(path.clone()) {
            if self.cycle_denied.contains(path) {
                return None;
            }
            self.assumed_owned.insert(path.clone());
            return Some(BTreeSet::new());
        }

        let Some(info) = self.raw_types.get(path).cloned() else {
            visiting.remove(path);
            return None;
        };

        let result: Option<BTreeSet<TypePath>> = match info {
            RawTypeInfo::LocalClass {
                is_rust_class,
                generic_param_count,
                fields,
                ..
            } => {
                if is_rust_class || generic_param_count > 0 {
                    None
                } else {
                    let mut rcs = BTreeSet::new();
                    let mut ok = true;
                    for (_, tmpl) in &fields {
                        if !self.collect_template_owned_rust_classes(tmpl, visiting, &mut rcs) {
                            ok = false;
                            break;
                        }
                    }
                    ok.then_some(rcs)
                }
            }
            RawTypeInfo::ImportedClass {
                dep_idx,
                is_rust_class,
                generic_param_count,
                fields,
                ..
            } => {
                if is_rust_class || generic_param_count > 0 {
                    None
                } else {
                    let ok = fields
                        .iter()
                        .all(|(_, ty)| self.wire_ty_has_owned(dep_idx, ty, visiting));
                    ok.then(BTreeSet::new)
                }
            }
            RawTypeInfo::LocalEnum { .. } | RawTypeInfo::ImportedEnum { .. } => {
                Some(BTreeSet::new())
            }
        };

        visiting.remove(path);

        match result {
            Some(rcs) if rcs.is_empty() => {
                self.class_has_owned.insert(path.clone(), true);
                Some(rcs)
            }
            Some(rcs) => {
                // Verify every referenced `rust class` belongs to the exact same local crate.
                let mut shared_crate: Option<String> = None;
                let mut same_crate = true;
                for rc in &rcs {
                    let Some(c) = self.class_rust_crate.get(rc) else {
                        same_crate = false;
                        break;
                    };
                    if let Some(prev) = &shared_crate {
                        if prev != c {
                            same_crate = false;
                            break;
                        }
                    } else {
                        shared_crate = Some(c.clone());
                    }
                }
                self.class_has_owned.insert(path.clone(), false);
                if same_crate && let Some(c) = shared_crate {
                    let params: Vec<TypePath> = rcs.iter().cloned().collect();
                    self.class_owned_rust_params
                        .insert(path.clone(), (params, Some(c)));
                    Some(rcs)
                } else {
                    None
                }
            }
            None => {
                self.class_has_owned.insert(path.clone(), false);
                None
            }
        }
    }

    fn collect_template_owned_rust_classes(
        &mut self,
        tmpl: &TyTemplate,
        visiting: &mut HashSet<TypePath>,
        out_rcs: &mut BTreeSet<TypePath>,
    ) -> bool {
        match tmpl {
            TyTemplate::Int
            | TyTemplate::Float
            | TyTemplate::Bool
            | TyTemplate::Null
            | TyTemplate::Never
            | TyTemplate::String
            | TyTemplate::Uint8Array
            | TyTemplate::Bigint
            | TyTemplate::Literal(..)
            | TyTemplate::Enum(_)
            | TyTemplate::EnumVariant(_, _) => true,
            TyTemplate::TypeAlias(td_id) => self.json_type_defs.contains(td_id),
            TyTemplate::Class(td_id, _) => {
                let Some(path) = self.type_def_paths.get(td_id).cloned() else {
                    return false;
                };
                if self.class_is_rust.get(&path).copied().unwrap_or(false) {
                    if !self.is_stdlib && self.class_rust_crate.contains_key(&path) {
                        out_rcs.insert(path);
                        return true;
                    }
                    return false;
                }
                let Some(sub_rcs) = self.compute_class_owned_info(&path, visiting) else {
                    return false;
                };
                out_rcs.extend(sub_rcs);
                true
            }
            TyTemplate::List(inner) => {
                self.collect_template_owned_rust_classes(inner, visiting, out_rcs)
            }
            TyTemplate::Map { key, value } => {
                self.collect_template_owned_rust_classes(key, visiting, out_rcs)
                    && self.collect_template_owned_rust_classes(value, visiting, out_rcs)
            }
            TyTemplate::Tuple(elems) => elems
                .iter()
                .all(|e| self.collect_template_owned_rust_classes(e, visiting, out_rcs)),
            TyTemplate::Union(members) => {
                if extract_literal_set_from_template_union(members).is_some() {
                    return true;
                }
                let mut flat = Vec::new();
                flatten_template_union(members, &mut flat);
                let non_null: Vec<&TyTemplate> = flat
                    .into_iter()
                    .filter(|m| !matches!(m, TyTemplate::Null))
                    .collect();
                match non_null.len() {
                    0 => true,
                    1 => self.collect_template_owned_rust_classes(non_null[0], visiting, out_rcs),
                    _ => {
                        !self.is_stdlib
                            && self.is_distinguishable_owned_union(
                                &non_null,
                                visiting,
                                |this, m, v| {
                                    !this.is_rust_class_template(m)
                                        && this.collect_template_owned_rust_classes(m, v, out_rcs)
                                },
                                Self::template_disc_key,
                            )
                    }
                }
            }
            TyTemplate::Interface(..)
            | TyTemplate::Function { .. }
            | TyTemplate::Future(..)
            | TyTemplate::Type
            | TyTemplate::Resource
            | TyTemplate::PromptAst
            | TyTemplate::TypeArgRef(_)
            | TyTemplate::AssociatedTypeProjection { .. }
            | TyTemplate::Unknown => false,
        }
    }

    fn is_rust_class_template(&self, tmpl: &TyTemplate) -> bool {
        matches!(tmpl, TyTemplate::Class(id, _) if self
            .type_def_paths
            .get(id)
            .is_some_and(|path| self.class_is_rust.get(path).copied().unwrap_or(false)))
    }

    fn is_distinguishable_owned_union<T>(
        &mut self,
        non_null: &[&T],
        visiting: &mut HashSet<TypePath>,
        mut is_owned: impl FnMut(&mut Self, &T, &mut HashSet<TypePath>) -> bool,
        disc_key: impl Fn(&Self, &T) -> Option<UnionDiscKey>,
    ) -> bool {
        let mut seen = HashSet::new();
        for m in non_null {
            if !is_owned(self, m, visiting) {
                return false;
            }
            let Some(key) = disc_key(self, m) else {
                return false;
            };
            if !seen.insert(key) {
                return false;
            }
        }
        true
    }

    fn template_disc_key(&self, tmpl: &TyTemplate) -> Option<UnionDiscKey> {
        match tmpl {
            TyTemplate::Int => Some(UnionDiscKey::Int),
            TyTemplate::Float => Some(UnionDiscKey::Float),
            TyTemplate::Bool => Some(UnionDiscKey::Bool),
            TyTemplate::String => Some(UnionDiscKey::String),
            TyTemplate::Uint8Array => Some(UnionDiscKey::Bytes),
            TyTemplate::Bigint => Some(UnionDiscKey::Bigint),
            TyTemplate::Enum(td_id) | TyTemplate::EnumVariant(td_id, _) => self
                .type_def_paths
                .get(td_id)
                .cloned()
                .map(UnionDiscKey::Enum),
            TyTemplate::Class(td_id, _) => self
                .type_def_paths
                .get(td_id)
                .cloned()
                .map(UnionDiscKey::Class),
            TyTemplate::List(_) => Some(UnionDiscKey::List),
            TyTemplate::Map { .. } => Some(UnionDiscKey::Map),
            TyTemplate::Tuple(elems) => Some(UnionDiscKey::Tuple(elems.len())),
            _ => None,
        }
    }

    fn wire_ty_has_owned(
        &mut self,
        dep_idx: usize,
        ty: &Ty<WireName>,
        visiting: &mut HashSet<TypePath>,
    ) -> bool {
        let expanded = self.expand_wire_ty(dep_idx, ty);
        self.resolved_wire_ty_has_owned(&expanded, visiting)
    }

    fn resolved_wire_ty_has_owned(
        &mut self,
        ty: &Ty<ResolvedWireName>,
        visiting: &mut HashSet<TypePath>,
    ) -> bool {
        match ty {
            Ty::Int
            | Ty::Float
            | Ty::Bool
            | Ty::Null
            | Ty::Never
            | Ty::String
            | Ty::Uint8Array
            | Ty::Bigint
            | Ty::Literal(..)
            | Ty::Enum(_)
            | Ty::EnumVariant(_, _) => true,
            Ty::TypeAlias(head) => !self.is_stdlib && self.is_baml_json_resolved_name(head),
            Ty::Class(head, _) => {
                let Some(path) = self.resolve_resolved_name(head) else {
                    return false;
                };
                self.compute_class_owned_info(&path, visiting)
                    .is_some_and(|rcs| rcs.is_empty())
            }
            Ty::List(inner) => self.resolved_wire_ty_has_owned(inner, visiting),
            Ty::Map { key, value } => {
                self.resolved_wire_ty_has_owned(key, visiting)
                    && self.resolved_wire_ty_has_owned(value, visiting)
            }
            Ty::Tuple(elems) => elems
                .iter()
                .all(|e| self.resolved_wire_ty_has_owned(e, visiting)),
            Ty::Union(members) => {
                if extract_literal_set_from_wire_union(members).is_some() {
                    return true;
                }
                let mut flat = Vec::new();
                flatten_wire_union(members, &mut flat);
                let non_null: Vec<&Ty<ResolvedWireName>> =
                    flat.into_iter().filter(|m| !m.is_null()).collect();
                match non_null.len() {
                    0 => true,
                    1 => self.resolved_wire_ty_has_owned(non_null[0], visiting),
                    _ => {
                        !self.is_stdlib
                            && self.is_distinguishable_owned_union(
                                &non_null,
                                visiting,
                                Self::resolved_wire_ty_has_owned,
                                Self::resolved_wire_disc_key,
                            )
                    }
                }
            }
            Ty::Interface(..)
            | Ty::Function { .. }
            | Ty::Future(..)
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
            | Ty::TypeVar(_)
            | Ty::GenericTypeAlias(..)
            | Ty::AssociatedTypeProjection { .. }
            | Ty::Unknown
            | Ty::Error => false,
        }
    }

    fn resolved_wire_disc_key(&self, ty: &Ty<ResolvedWireName>) -> Option<UnionDiscKey> {
        match ty {
            Ty::Int => Some(UnionDiscKey::Int),
            Ty::Float => Some(UnionDiscKey::Float),
            Ty::Bool => Some(UnionDiscKey::Bool),
            Ty::String => Some(UnionDiscKey::String),
            Ty::Uint8Array => Some(UnionDiscKey::Bytes),
            Ty::Bigint => Some(UnionDiscKey::Bigint),
            Ty::Enum(head) | Ty::EnumVariant(head, _) => {
                self.resolve_resolved_name(head).map(UnionDiscKey::Enum)
            }
            Ty::Class(head, _) => self.resolve_resolved_name(head).map(UnionDiscKey::Class),
            Ty::List(_) => Some(UnionDiscKey::List),
            Ty::Map { .. } => Some(UnionDiscKey::Map),
            Ty::Tuple(elems) => Some(UnionDiscKey::Tuple(elems.len())),
            _ => None,
        }
    }

    fn reserve_synthetic_type_path(
        &self,
        ns: &[String],
        mut candidate: String,
        collision_suffix: &str,
    ) -> TypePath {
        while matches!(
            candidate.as_str(),
            "Functions" | "Natives" | "Methods" | "Rust"
        ) || self
            .raw_types
            .contains_key(&TypePath::new(ns.to_vec(), candidate.clone()))
            || self
                .common_types
                .contains_key(&TypePath::new(ns.to_vec(), candidate.clone()))
        {
            candidate.push_str(collision_suffix);
        }
        TypePath::new(ns.to_vec(), candidate)
    }

    fn register_literal_type(
        &mut self,
        ns: &[String],
        hint: &str,
        ordered_lits: Vec<PlannedLiteral>,
    ) -> PlannedTy {
        let mut deduped: Vec<PlannedLiteral> = Vec::with_capacity(ordered_lits.len());
        for lit in ordered_lits {
            if !deduped.contains(&lit) {
                deduped.push(lit);
            }
        }
        let canon_key = canonical_literal_key(&deduped);
        let lookup_key = (ns.to_vec(), canon_key);
        if let Some(existing) = self.literal_types.get(&lookup_key) {
            return if deduped.len() == 1 {
                PlannedTy::LiteralUnit(existing.clone())
            } else {
                PlannedTy::LiteralEnum(existing.clone())
            };
        }

        let base_name = self
            .literal_alias_hints
            .get(&lookup_key)
            .cloned()
            .unwrap_or_else(|| {
                let p = to_pascal_case(hint);
                if p.is_empty() {
                    "Literal".to_string()
                } else {
                    p
                }
            });
        let path = self.reserve_synthetic_type_path(ns, base_name, "Lit");
        let runtime_name = path.display_dotted();
        self.literal_types.insert(lookup_key, path.clone());

        if deduped.len() == 1 {
            let value = deduped.pop().expect("len == 1");
            self.common_types.insert(
                path.clone(),
                PlannedTypeDef::LiteralUnit {
                    path: path.clone(),
                    runtime_name,
                    value,
                },
            );
            PlannedTy::LiteralUnit(path)
        } else {
            let mut used_vnames = HashSet::new();
            let mut variants = Vec::with_capacity(deduped.len());
            for lit in deduped {
                let base_v = variant_name_for_literal(&lit);
                let mut vname = base_v.clone();
                let mut suffix = 2usize;
                while !used_vnames.insert(vname.clone()) {
                    vname = format!("{base_v}_{suffix}");
                    suffix += 1;
                }
                variants.push((vname, lit));
            }
            self.common_types.insert(
                path.clone(),
                PlannedTypeDef::LiteralEnum {
                    path: path.clone(),
                    runtime_name,
                    variants,
                },
            );
            PlannedTy::LiteralEnum(path)
        }
    }

    fn register_concrete_union(
        &mut self,
        ns: &[String],
        hint: &str,
        members: Vec<PlannedTy>,
    ) -> PlannedTy {
        let lookup_key = (ns.to_vec(), members.clone());
        if let Some(existing) = self.concrete_union_types.get(&lookup_key) {
            return self.build_planned_union(existing.clone());
        }

        let base_name = {
            let p = to_pascal_case(hint);
            if p.is_empty() { "Union".to_string() } else { p }
        };
        let path = self.reserve_synthetic_type_path(ns, base_name, "Union");
        let runtime_name = path.display_dotted();
        self.concrete_union_types.insert(lookup_key, path.clone());

        let mut counts: HashMap<String, usize> = HashMap::new();
        for ty in &members {
            *counts.entry(ty.variant_short_name()).or_default() += 1;
        }
        let mut used = HashSet::new();
        let mut variants = Vec::with_capacity(members.len());
        for ty in members {
            let short = ty.variant_short_name();
            let mut vname =
                if counts.get(&short).copied().unwrap_or(0) == 1 && !used.contains(&short) {
                    short
                } else {
                    ty.variant_qualified_name()
                };
            while !used.insert(vname.clone()) {
                vname.push('_');
            }
            variants.push((vname, ty));
        }

        let params: BTreeSet<TypePath> = variants
            .iter()
            .filter_map(|(_, ty)| ty.rust_class_params())
            .flat_map(|(params, _)| params.iter().cloned())
            .collect();
        self.common_types.insert(
            path.clone(),
            PlannedTypeDef::ConcreteUnion {
                path: path.clone(),
                runtime_name,
                variants,
                owned_rust_class_params: params.into_iter().collect(),
            },
        );
        self.build_planned_union(path)
    }

    fn build_planned_union(&self, path: TypePath) -> PlannedTy {
        let params = match self.common_types.get(&path) {
            Some(PlannedTypeDef::ConcreteUnion {
                owned_rust_class_params,
                ..
            }) => owned_rust_class_params.clone(),
            _ => vec![],
        };
        PlannedTy::ConcreteUnion {
            path,
            owned_rust_class_symbols: self.class_symbols(&params),
            owned_rust_class_crate: params
                .first()
                .and_then(|rc| self.class_rust_crate.get(rc).cloned()),
            owned_rust_class_params: params,
        }
    }

    fn class_symbols(&self, classes: &[TypePath]) -> Vec<String> {
        classes
            .iter()
            .map(|rc| self.class_symbol.get(rc).cloned().unwrap_or_default())
            .collect()
    }

    fn lower_literal(&mut self, lit: &baml_type::Literal, ns: &[String], hint: &str) -> PlannedTy {
        match lit {
            baml_type::Literal::Int(v) => {
                self.register_literal_type(ns, hint, vec![PlannedLiteral::Int(*v)])
            }
            baml_type::Literal::String(s) => {
                self.register_literal_type(ns, hint, vec![PlannedLiteral::Str(s.clone())])
            }
            baml_type::Literal::Bool(b) => {
                self.register_literal_type(ns, hint, vec![PlannedLiteral::Bool(*b)])
            }
            baml_type::Literal::Bigint(_) => PlannedTy::Bigint,
            baml_type::Literal::Float(_) => PlannedTy::Float,
        }
    }

    fn build_planned_enum(&self, path: TypePath) -> PlannedTy {
        let symbol_name = self.enum_symbol.get(&path).cloned().unwrap_or_default();
        PlannedTy::Enum { path, symbol_name }
    }

    fn build_planned_class(&self, path: TypePath) -> PlannedTy {
        let is_rust_class = self.class_is_rust.get(&path).copied().unwrap_or(false);
        let has_owned = self.class_has_owned.get(&path).copied().unwrap_or(false);
        let rust_class_crate = self.class_rust_crate.get(&path).cloned();
        let (owned_rust_class_params, owned_rust_class_crate) = self
            .class_owned_rust_params
            .get(&path)
            .cloned()
            .unwrap_or_default();
        let owned_rust_class_symbols = self.class_symbols(&owned_rust_class_params);
        let symbol_name = self.class_symbol.get(&path).cloned().unwrap_or_default();
        PlannedTy::Class {
            path,
            is_rust_class,
            has_owned,
            rust_class_crate,
            owned_rust_class_params,
            owned_rust_class_symbols,
            owned_rust_class_crate,
            symbol_name,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_union<'b, T>(
        &mut self,
        lits: Option<(Vec<PlannedLiteral>, bool)>,
        members: &'b [T],
        ns: &[String],
        hint: &str,
        flatten: impl Fn(&'b [T], &mut Vec<&'b T>),
        is_null: impl Fn(&T) -> bool,
        disc_key: impl Fn(&Self, &T) -> Option<UnionDiscKey>,
        mut lower_elem: impl FnMut(&mut Self, &T, &[String], &str) -> PlannedTy,
    ) -> PlannedTy {
        if let Some((lits, has_null)) = lits {
            let inner = self.register_literal_type(ns, hint, lits);
            return if has_null {
                PlannedTy::Option(Box::new(inner))
            } else {
                inner
            };
        }
        let mut flat = Vec::new();
        flatten(members, &mut flat);
        let has_null = flat.iter().any(|m| is_null(m));
        let non_null: Vec<&T> = flat.into_iter().filter(|m| !is_null(m)).collect();
        match non_null.len() {
            0 => PlannedTy::Null,
            1 => {
                let inner = lower_elem(self, non_null[0], ns, hint);
                if has_null {
                    match inner {
                        PlannedTy::Option(inner) => PlannedTy::Option(inner),
                        other => PlannedTy::Option(Box::new(other)),
                    }
                } else {
                    inner
                }
            }
            _ => {
                if !self.is_stdlib {
                    let mut lowered_members: Vec<PlannedTy> = Vec::with_capacity(non_null.len());
                    let mut seen_keys = HashSet::new();
                    let mut distinguishable = true;
                    for m in &non_null {
                        let Some(key) = disc_key(self, m) else {
                            distinguishable = false;
                            break;
                        };
                        if !seen_keys.insert(key) {
                            distinguishable = false;
                            break;
                        }
                        let lowered = lower_elem(self, m, ns, hint);
                        // A member that is a `rust class` itself would make its
                        // `From` impl overlap the one every type has.
                        if !lowered.has_owned() && lowered.rust_class_params().is_none() {
                            distinguishable = false;
                            break;
                        }
                        if !lowered_members.contains(&lowered) {
                            lowered_members.push(lowered);
                        }
                    }
                    let crates: BTreeSet<&String> = lowered_members
                        .iter()
                        .filter_map(|m| m.rust_class_params())
                        .flat_map(|(params, _)| params)
                        .filter_map(|rc| self.class_rust_crate.get(rc))
                        .collect();
                    if distinguishable && crates.len() < 2 && lowered_members.len() >= 2 {
                        let union_ty = self.register_concrete_union(ns, hint, lowered_members);
                        return if has_null {
                            PlannedTy::Option(Box::new(union_ty))
                        } else {
                            union_ty
                        };
                    }
                }
                if has_null {
                    PlannedTy::Option(Box::new(PlannedTy::Any))
                } else {
                    PlannedTy::Any
                }
            }
        }
    }

    fn lower_template(&mut self, tmpl: &TyTemplate, ns: &[String], hint: &str) -> PlannedTy {
        match tmpl {
            TyTemplate::Int => PlannedTy::Int,
            TyTemplate::Float => PlannedTy::Float,
            TyTemplate::Bool => PlannedTy::Bool,
            TyTemplate::Null => PlannedTy::Null,
            TyTemplate::Never => PlannedTy::Never,
            TyTemplate::String => PlannedTy::String,
            TyTemplate::Uint8Array => PlannedTy::Uint8Array,
            TyTemplate::Bigint => PlannedTy::Bigint,
            TyTemplate::TypeAlias(td_id) if self.json_type_defs.contains(td_id) => PlannedTy::Json,
            TyTemplate::Literal(lit, _) => self.lower_literal(lit, ns, hint),
            TyTemplate::Enum(td_id) | TyTemplate::EnumVariant(td_id, _) => self
                .type_def_paths
                .get(td_id)
                .cloned()
                .map_or(PlannedTy::Any, |path| self.build_planned_enum(path)),
            TyTemplate::Class(td_id, _) => self
                .type_def_paths
                .get(td_id)
                .cloned()
                .map_or(PlannedTy::Any, |path| self.build_planned_class(path)),
            TyTemplate::List(inner) => {
                PlannedTy::List(Box::new(self.lower_template(inner, ns, hint)))
            }
            TyTemplate::Map { key, value } => PlannedTy::Map {
                key: Box::new(self.lower_template(key, ns, hint)),
                value: Box::new(self.lower_template(value, ns, hint)),
            },
            TyTemplate::Tuple(elems) => PlannedTy::Tuple(
                elems
                    .iter()
                    .map(|e| self.lower_template(e, ns, hint))
                    .collect(),
            ),
            TyTemplate::Union(members) => self.lower_union(
                extract_literal_set_from_template_union(members),
                members,
                ns,
                hint,
                flatten_template_union,
                |m| matches!(m, TyTemplate::Null),
                Self::template_disc_key,
                Self::lower_template,
            ),
            TyTemplate::Type => PlannedTy::TypeHandle,
            TyTemplate::Function { params, ret, .. } => PlannedTy::Func {
                params: params
                    .iter()
                    .map(|p| self.lower_template(&p.ty, ns, hint))
                    .collect(),
                ret: Box::new(self.lower_template(ret, ns, hint)),
            },
            TyTemplate::Interface(..)
            | TyTemplate::Future(..)
            | TyTemplate::Resource
            | TyTemplate::PromptAst
            | TyTemplate::TypeAlias(_)
            | TyTemplate::TypeArgRef(_)
            | TyTemplate::AssociatedTypeProjection { .. }
            | TyTemplate::Unknown => PlannedTy::Any,
        }
    }

    fn lower_wire_ty(
        &mut self,
        dep_idx: usize,
        ty: &Ty<WireName>,
        ns: &[String],
        hint: &str,
    ) -> PlannedTy {
        let expanded = self.expand_wire_ty(dep_idx, ty);
        self.lower_resolved_wire_ty(&expanded, ns, hint)
    }

    fn lower_resolved_wire_ty(
        &mut self,
        ty: &Ty<ResolvedWireName>,
        ns: &[String],
        hint: &str,
    ) -> PlannedTy {
        match ty {
            Ty::Int => PlannedTy::Int,
            Ty::Float => PlannedTy::Float,
            Ty::Bool => PlannedTy::Bool,
            Ty::Null => PlannedTy::Null,
            Ty::Never => PlannedTy::Never,
            Ty::String => PlannedTy::String,
            Ty::Uint8Array => PlannedTy::Uint8Array,
            Ty::Bigint => PlannedTy::Bigint,
            Ty::TypeAlias(head) if !self.is_stdlib && self.is_baml_json_resolved_name(head) => {
                PlannedTy::Json
            }
            Ty::Literal(lit, _) => self.lower_literal(lit, ns, hint),
            Ty::Enum(head) | Ty::EnumVariant(head, _) => self
                .resolve_resolved_name(head)
                .map_or(PlannedTy::Any, |path| self.build_planned_enum(path)),
            Ty::Class(head, _) => self
                .resolve_resolved_name(head)
                .map_or(PlannedTy::Any, |path| self.build_planned_class(path)),
            Ty::List(inner) => {
                PlannedTy::List(Box::new(self.lower_resolved_wire_ty(inner, ns, hint)))
            }
            Ty::Map { key, value } => PlannedTy::Map {
                key: Box::new(self.lower_resolved_wire_ty(key, ns, hint)),
                value: Box::new(self.lower_resolved_wire_ty(value, ns, hint)),
            },
            Ty::Tuple(elems) => PlannedTy::Tuple(
                elems
                    .iter()
                    .map(|e| self.lower_resolved_wire_ty(e, ns, hint))
                    .collect(),
            ),
            Ty::Union(members) => self.lower_union(
                extract_literal_set_from_wire_union(members),
                members,
                ns,
                hint,
                flatten_wire_union,
                Ty::is_null,
                Self::resolved_wire_disc_key,
                Self::lower_resolved_wire_ty,
            ),
            Ty::Type => PlannedTy::TypeHandle,
            Ty::Function { params, ret, .. } => PlannedTy::Func {
                params: params
                    .iter()
                    .map(|p| self.lower_resolved_wire_ty(&p.ty, ns, hint))
                    .collect(),
                ret: Box::new(self.lower_resolved_wire_ty(ret, ns, hint)),
            },
            Ty::Interface(..)
            | Ty::Future(..)
            | Ty::Resource
            | Ty::PromptAst
            | Ty::TypeAlias(_)
            | Ty::TypeVar(_)
            | Ty::GenericTypeAlias(..)
            | Ty::AssociatedTypeProjection { .. }
            | Ty::Unknown
            | Ty::Error => PlannedTy::Any,
        }
    }

    fn collect_panics(&mut self) {
        let mut raw_panics: Vec<(TypePath, bool)> = Vec::new();
        for def in self.common_types.values() {
            if let PlannedTypeDef::Class {
                path,
                is_panic: true,
                owned_fields,
                ..
            } = def
            {
                raw_panics.push((path.clone(), owned_fields.is_some()));
            }
        }

        // Count short-name frequencies to disambiguate any collisions cleanly.
        let mut short_counts: HashMap<String, usize> = HashMap::new();
        for (path, _) in &raw_panics {
            *short_counts.entry(to_pascal_case(&path.name)).or_default() += 1;
        }

        let mut used_names = HashSet::new();
        for (path, has_owned) in raw_panics {
            let short = to_pascal_case(&path.name);
            let mut variant_name = if short_counts.get(&short).copied().unwrap_or(0) == 1 {
                short
            } else {
                let mut parts: Vec<String> =
                    path.modules.iter().map(|m| to_pascal_case(m)).collect();
                parts.push(to_pascal_case(&path.name));
                parts.join("")
            };
            while !used_names.insert(variant_name.clone()) {
                variant_name.push('_');
            }
            self.panics.push(PanicVariantPlan {
                variant_name,
                path,
                has_owned,
            });
        }
    }

    fn collect_crates(&mut self) -> Result<(), CodegenError> {
        let mut crate_rust_classes: BTreeMap<String, Vec<TypePath>> = BTreeMap::new();
        let mut crate_traits: BTreeMap<String, BTreeMap<TraitOwner, Vec<PlannedRustFn>>> =
            BTreeMap::new();

        // 1. Collect every local `rust class` into its target crate.
        for def in self.bcu.type_defs.locals() {
            if let LocalTypeDecl::Class(cls) = &def.decl
                && let Some(rust_cls) = &cls.rust
            {
                let crate_name = rust_cls.crate_name.as_ref().map_or_else(
                    || DEFAULT_CRATE_NAME.to_string(),
                    |n| n.as_str().to_string(),
                );
                if self.opts.external_crates.contains(crate_name.as_str()) {
                    continue;
                }
                let path = local_type_path(def);
                crate_rust_classes.entry(crate_name).or_default().push(path);
            }
        }

        // 2. Collect every local `rust function` into its target crate & trait owner.
        let bcu = self.bcu;
        for local_func in bcu.funcs.locals() {
            let MirFunctionKind::Builtin {
                rust: Some(rust_meta),
                ..
            } = &local_func.body.kind
            else {
                continue;
            };

            let inherited_class_crate = if rust_meta.crate_name.is_none()
                && let FuncKey::Method { class, .. } = &local_func.key
                && self.bcu.type_defs.is_local(*class)
                && let LocalTypeDecl::Class(cls_decl) =
                    &self.bcu.type_defs.locals()[class.as_usize()].decl
            {
                cls_decl.rust.as_ref().and_then(|r| r.crate_name.as_ref())
            } else {
                None
            };
            let crate_name = rust_meta
                .crate_name
                .as_ref()
                .or(inherited_class_crate)
                .map_or_else(
                    || DEFAULT_CRATE_NAME.to_string(),
                    |n| n.as_str().to_string(),
                );
            if self.opts.external_crates.contains(crate_name.as_str()) {
                continue;
            }

            let Some(sig) = &local_func.body.signature else {
                return Err(CodegenError::MissingSignature {
                    func: format!("{:?}", local_func.key),
                });
            };

            let (owner, fn_name, display_path, symbol_name, enclosing_rust_class) =
                match &local_func.key {
                    FuncKey::Free(wire) => {
                        let ns: Vec<String> = wire
                            .namespace()
                            .iter()
                            .map(|n| n.as_str().to_string())
                            .collect();
                        let fn_name = wire.name().as_str().to_string();
                        let display_path = if ns.is_empty() {
                            format!("{}.{fn_name}", self.pkg_name)
                        } else {
                            format!("{}.{}.{fn_name}", self.pkg_name, ns.join("."))
                        };
                        let sym = mangle_rust_free_fn(&self.pkg_symbol_id, &ns, &fn_name);
                        (TraitOwner::Namespace(ns), fn_name, display_path, sym, None)
                    }
                    FuncKey::Method { class, name } => {
                        let cls_def = self
                            .bcu
                            .type_defs
                            .is_local(*class)
                            .then(|| &self.bcu.type_defs.locals()[class.as_usize()]);
                        let Some(cls_def) = cls_def else {
                            return Err(CodegenError::UnknownMethodOwner {
                                method: name.as_str().to_string(),
                            });
                        };
                        let LocalTypeDecl::Class(cls_decl) = &cls_def.decl else {
                            return Err(CodegenError::UnknownMethodOwner {
                                method: name.as_str().to_string(),
                            });
                        };
                        let cls_path = local_type_path(cls_def);
                        let is_rust_class = cls_decl.rust.is_some();
                        let method_name = name.as_str().to_string();
                        let display_path = format!(
                            "{}.{}.{method_name}",
                            self.pkg_name,
                            cls_path.display_dotted()
                        );
                        let sym = mangle_rust_method(
                            &self.pkg_symbol_id,
                            &cls_path.modules,
                            &cls_path.name,
                            &method_name,
                        );
                        (
                            TraitOwner::Class {
                                path: cls_path.clone(),
                                is_rust_class,
                            },
                            method_name,
                            display_path,
                            sym,
                            is_rust_class.then_some(cls_path),
                        )
                    }
                    // BEP-092 v4 forbids rust functions in interface / impl blocks.
                    FuncKey::InterfaceDefault { .. }
                    | FuncKey::ImplMethod { .. }
                    | FuncKey::GlobalInit(_)
                    | FuncKey::PackageInit
                    | FuncKey::TestInit => continue,
                };

            let planned_fn = self.plan_rust_fn(
                &crate_name,
                &owner,
                fn_name,
                display_path,
                symbol_name,
                rust_meta,
                sig,
                enclosing_rust_class.as_ref(),
            )?;

            crate_traits
                .entry(crate_name)
                .or_default()
                .entry(owner)
                .or_default()
                .push(planned_fn);
        }

        // 3. Assemble final `CratePlan` for every discovered crate.
        let all_crate_names: BTreeSet<String> = crate_rust_classes
            .keys()
            .chain(crate_traits.keys())
            .cloned()
            .collect();

        for crate_name in all_crate_names {
            let rust_classes = crate_rust_classes.remove(&crate_name).unwrap_or_default();
            let mut traits_map = crate_traits.remove(&crate_name).unwrap_or_default();
            // For user packages (`!is_stdlib`), ensure every `rust class` in this crate has a
            // `TraitPlan` (even with 0 methods) so `bindings_<crate>` always emits `pub trait Methods`
            // + `instance`/`borrow`/`share` helpers bounded on `T: self::Methods`.
            if !self.is_stdlib {
                for rc_path in &rust_classes {
                    traits_map
                        .entry(TraitOwner::Class {
                            path: rc_path.clone(),
                            is_rust_class: true,
                        })
                        .or_default();
                }
            }
            let traits: Vec<TraitPlan> = traits_map
                .into_iter()
                .map(|(owner, methods)| {
                    let same_crate_rust_classes =
                        collect_trait_same_crate_rust_classes(&owner, &methods);
                    TraitPlan {
                        owner,
                        methods,
                        same_crate_rust_classes,
                    }
                })
                .collect();

            let needs_natives_struct = traits.iter().any(|t| {
                matches!(
                    t.owner,
                    TraitOwner::Namespace(_)
                        | TraitOwner::Class {
                            is_rust_class: false,
                            ..
                        }
                )
            });

            let crate_slug = cargo_slug(&crate_name);
            let bindings_pkg_name = format!("baml_bindings_{}_{}", self.pkg_slug, crate_slug);
            let glue_pkg_name = format!("baml_glue_{}_{}", self.pkg_slug, crate_slug);
            let user_pkg_name = format!("baml_native_{}_{}", self.pkg_slug, crate_slug);

            self.crates.insert(
                crate_name.clone(),
                CratePlan {
                    crate_name,
                    bindings_pkg_name,
                    glue_pkg_name,
                    user_pkg_name,
                    needs_natives_struct,
                    rust_classes,
                    traits,
                },
            );
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_rust_fn(
        &mut self,
        crate_name: &str,
        owner: &TraitOwner,
        fn_name: String,
        display_path: String,
        symbol_name: String,
        rust_meta: &RustFnMeta,
        sig: &RuntimeSignature,
        enclosing_rust_class: Option<&TypePath>,
    ) -> Result<PlannedRustFn, CodegenError> {
        let is_async = rust_meta.directives.has(RustDirective::Async);
        let explicit_gc = rust_meta.directives.has(RustDirective::Gc);
        let owner_ns: Vec<String> = match owner {
            TraitOwner::Namespace(ns) => ns.clone(),
            TraitOwner::Class { path, .. } => path.modules.clone(),
        };

        // Determine if param 0 is `self`.
        let has_self_param = sig.param_names.first().is_some_and(|p| p == "self");
        let is_rust_class_self_method = enclosing_rust_class.is_some() && has_self_param;

        let mut params = Vec::new();
        for (idx, (pname, pty)) in sig
            .param_names
            .iter()
            .zip(sig.param_types.iter())
            .enumerate()
        {
            if idx == 0 && is_rust_class_self_method {
                continue;
            }
            let rust_param_name = if idx == 0 && pname == "self" {
                // `self` on a plain BAML class becomes `this` on `Natives`.
                "this".to_string()
            } else {
                pname.clone()
            };
            let lowered = self.lower_template(pty, &owner_ns, &rust_param_name);
            params.push(PlannedParam {
                name: rust_param_name,
                ty: lowered,
            });
        }

        let ret_hint = format!("{fn_name}_return");
        let return_ty = self.lower_template(&sig.return_type, &owner_ns, &ret_hint);
        let returns_own_rust_class = matches!(
            (&return_ty, enclosing_rust_class),
            (
                PlannedTy::Class {
                    path,
                    is_rust_class: true,
                    ..
                },
                Some(enclosing),
            ) if path == enclosing
        );

        let throws = self.plan_throws(owner, &owner_ns, &fn_name, &sig.throws_type);

        // Determine if this signature is eligible for Owned (non-GC) mode.
        let mut gc_reason: Option<String> = None;
        if !explicit_gc {
            if !sig.type_param_names.is_empty() {
                // Generic params require `//rust:gc` if any param/return/throw isn't owned,
                // or if type_params are present at all (BEP-092 passes `Type<'s>` under `//rust:gc`).
                gc_reason = Some("generic type parameters require //rust:gc".to_string());
            }
            if gc_reason.is_none() {
                for p in &params {
                    if !p.ty.has_owned_in_crate(crate_name) {
                        gc_reason = Some(format!(
                            "parameter `{}` has no owned Rust form (requires //rust:gc)",
                            p.name
                        ));
                        break;
                    }
                }
            }
            if gc_reason.is_none()
                && !returns_own_rust_class
                && !return_ty.has_owned_in_crate(crate_name)
            {
                gc_reason = Some("return type has no owned Rust form (requires //rust:gc)".into());
            }
            if gc_reason.is_none() {
                match &throws {
                    ThrowsPlan::Never => {}
                    ThrowsPlan::Single(ty) => {
                        // The sync glue boxes a same-crate `rust class` error itself.
                        let owned =
                            ty.has_owned() || (!is_async && ty.has_owned_in_crate(crate_name));
                        if !owned {
                            gc_reason = Some(
                                "thrown type has no owned Rust form (requires //rust:gc)".into(),
                            );
                        }
                    }
                    ThrowsPlan::Union {
                        variants,
                        has_dynamic,
                        ..
                    } => {
                        if *has_dynamic || variants.iter().any(|v| !v.ty.has_owned()) {
                            gc_reason = Some(
                                "dynamic or non-owned throws clause requires //rust:gc".into(),
                            );
                        }
                    }
                }
            }
        }

        let use_gc = if explicit_gc {
            true
        } else if let Some(reason) = gc_reason {
            if self.opts.implicit_gc_fallback {
                true
            } else {
                return Err(CodegenError::RequiresGcDirective {
                    fn_path: display_path,
                    reason,
                });
            }
        } else {
            false
        };

        let mode = match (use_gc, is_async) {
            (true, true) => CallMode::GcAsync,
            (true, false) => CallMode::GcSync,
            (false, true) => CallMode::OwnedAsync,
            (false, false) => {
                // Scalar sync fns with `throws never` use bare scalar C ABI:
                // - `is_stdlib`: direct `extern "C" fn(args...) -> ret` (no `BamlCtx`).
                // - `!is_stdlib`: unwind-safe `extern "C" fn(ctx: *mut BamlCtx, args...) -> ret`
                //   wrapping the call in `catch_bare_scalar` (`std::panic::catch_unwind` -> `UserPanic`),
                //   matching `baml_cranelift`'s `BareScalar { catch_unwind: !is_stdlib }` rule.
                let bare_scalar = !is_rust_class_self_method
                    && !returns_own_rust_class
                    && matches!(throws, ThrowsPlan::Never)
                    && params.iter().all(|p| {
                        matches!(p.ty, PlannedTy::Int | PlannedTy::Float | PlannedTy::Bool)
                    })
                    && return_ty.is_ffi_scalar();
                CallMode::OwnedSync { bare_scalar }
            }
        };

        // Under GC mode, `returns_own_rust_class` is false (returns `Root<'s, C::Instance>`).
        let returns_own_rust_class = !mode.is_gc() && returns_own_rust_class;
        let own_rust_class_symbol = if returns_own_rust_class {
            enclosing_rust_class.map(|cls| {
                mangle_class_symbol(&self.pkg_symbol_id, &cls.modules, cls.name.as_str())
            })
        } else {
            None
        };

        Ok(PlannedRustFn {
            name: fn_name,
            display_path,
            symbol_name,
            mode,
            is_rust_class_self_method,
            returns_own_rust_class,
            own_rust_class_symbol,
            type_param_names: sig.type_param_names.clone(),
            params,
            return_ty,
            throws,
        })
    }

    fn plan_throws(
        &mut self,
        owner: &TraitOwner,
        owner_ns: &[String],
        fn_name: &str,
        throws_tmpl: &TyTemplate,
    ) -> ThrowsPlan {
        let mut raw_leaves = Vec::new();
        flatten_throws_leaves(throws_tmpl, &mut raw_leaves);
        if raw_leaves.is_empty() {
            return ThrowsPlan::Never;
        }

        let mut concrete: Vec<PlannedTy> = Vec::new();
        let mut has_dynamic = false;
        let err_hint = format!("{fn_name}_err");
        for leaf in raw_leaves {
            let lowered = self.lower_template(leaf, owner_ns, &err_hint);
            match lowered {
                PlannedTy::Never => {}
                PlannedTy::Any | PlannedTy::TypeHandle | PlannedTy::Func { .. } => {
                    has_dynamic = true;
                }
                other => {
                    if !concrete.contains(&other) {
                        concrete.push(other);
                    }
                }
            }
        }

        if !has_dynamic && concrete.is_empty() {
            return ThrowsPlan::Never;
        }
        if !has_dynamic && concrete.len() == 1 {
            return ThrowsPlan::Single(concrete.pop().expect("len == 1"));
        }

        // Default to `<FnName>Error`, falling back to `<FnName>Throws` if a BAML
        // class/enum in the same namespace already claims that name (e.g.
        // `baml.json.decode` vs `class baml.json.DecodeError`).
        let base_pascal = to_pascal_case(fn_name);
        let default_name = format!("{base_pascal}Error");
        let collides_with_type = |candidate: &str| match owner {
            TraitOwner::Namespace(ns) => self
                .common_types
                .contains_key(&TypePath::new(ns.clone(), candidate.to_string())),
            TraitOwner::Class { .. } => {
                matches!(candidate, "Instance" | "Owned" | "Rust")
            }
        };
        let mut enum_name = if collides_with_type(&default_name) {
            format!("{base_pascal}Throws")
        } else {
            default_name
        };
        while collides_with_type(&enum_name) {
            enum_name.push('_');
        }

        // Disambiguate short variant names across concrete leaves.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for ty in &concrete {
            *counts.entry(ty.variant_short_name()).or_default() += 1;
        }
        let mut used = HashSet::new();
        used.insert("Panic".to_string());
        if has_dynamic {
            used.insert("Dynamic".to_string());
        }

        let mut variants = Vec::with_capacity(concrete.len());
        for ty in concrete {
            let short = ty.variant_short_name();
            let mut vname =
                if counts.get(&short).copied().unwrap_or(0) == 1 && !used.contains(&short) {
                    short
                } else {
                    ty.variant_qualified_name()
                };
            while !used.insert(vname.clone()) {
                vname.push('_');
            }
            variants.push(ErrorVariantPlan {
                variant_name: vname,
                ty,
            });
        }

        ThrowsPlan::Union {
            enum_name,
            variants,
            has_dynamic,
        }
    }

    /// CRITICAL REVIEW FIX #10: Prune `common_types` to the transitive closure of:
    /// (a) all local package types,
    /// (b) all dependency types transitively referenced by the package's `rust function` /
    ///     `rust class` signatures & `throws` clauses (and local class fields), and
    /// (c) all visible `is_panic` classes (for `OwnedPanic` / `Panic<'s>` / `AsyncPanic<'s>`).
    fn prune_common_types(&mut self) {
        let mut reachable: HashSet<TypePath> = HashSet::new();
        let mut queue: VecDeque<TypePath> = VecDeque::new();

        let enqueue =
            |p: &TypePath, reachable: &mut HashSet<TypePath>, queue: &mut VecDeque<TypePath>| {
                if reachable.insert(p.clone()) {
                    queue.push_back(p.clone());
                }
            };

        // (a) All local package types.
        for path in &self.local_type_paths {
            enqueue(path, &mut reachable, &mut queue);
        }
        // (c) All visible `is_panic` classes.
        for p in &self.panics {
            enqueue(&p.path, &mut reachable, &mut queue);
        }
        // (b) All types referenced by any `rust function` / `rust class` signature & `throws`.
        for crate_plan in self.crates.values() {
            for rc in &crate_plan.rust_classes {
                enqueue(rc, &mut reachable, &mut queue);
            }
            for tp in &crate_plan.traits {
                if let TraitOwner::Class { path, .. } = &tp.owner {
                    enqueue(path, &mut reachable, &mut queue);
                }
                for rc in tp.same_crate_rust_classes.keys() {
                    enqueue(rc, &mut reachable, &mut queue);
                }
                for func in &tp.methods {
                    for param in &func.params {
                        collect_type_paths_in_ty(&param.ty, &mut |p| {
                            enqueue(p, &mut reachable, &mut queue);
                        });
                    }
                    collect_type_paths_in_ty(&func.return_ty, &mut |p| {
                        enqueue(p, &mut reachable, &mut queue);
                    });
                    match &func.throws {
                        ThrowsPlan::Never => {}
                        ThrowsPlan::Single(ty) => {
                            collect_type_paths_in_ty(ty, &mut |p| {
                                enqueue(p, &mut reachable, &mut queue);
                            });
                        }
                        ThrowsPlan::Union { variants, .. } => {
                            for v in variants {
                                collect_type_paths_in_ty(&v.ty, &mut |p| {
                                    enqueue(p, &mut reachable, &mut queue);
                                });
                            }
                        }
                    }
                }
            }
        }

        // Compute transitive closure over class fields & concrete union variants.
        while let Some(path) = queue.pop_front() {
            let Some(def) = self.common_types.get(&path) else {
                continue;
            };
            match def {
                PlannedTypeDef::Class {
                    owned_fields,
                    alloc_fields,
                    owned_rust_class_params,
                    ..
                } => {
                    for rc in owned_rust_class_params {
                        enqueue(rc, &mut reachable, &mut queue);
                    }
                    let owned = owned_fields.iter().flatten().map(|f| &f.ty);
                    let alloc = alloc_fields.iter().flatten().map(|(_, ty)| ty);
                    for fty in owned.chain(alloc) {
                        collect_type_paths_in_ty(fty, &mut |p| {
                            enqueue(p, &mut reachable, &mut queue);
                        });
                    }
                }
                PlannedTypeDef::ConcreteUnion { variants, .. } => {
                    for (_, vty) in variants {
                        collect_type_paths_in_ty(vty, &mut |p| {
                            enqueue(p, &mut reachable, &mut queue);
                        });
                    }
                }
                PlannedTypeDef::Enum { .. }
                | PlannedTypeDef::LiteralEnum { .. }
                | PlannedTypeDef::LiteralUnit { .. } => {}
            }
        }

        self.common_types.retain(|path, _| reachable.contains(path));
    }

    fn finish(self) -> RustWorkspacePlan {
        let common_pkg_name = format!("baml_common_bindings_{}", self.pkg_slug);
        RustWorkspacePlan {
            pkg_name: self.pkg_name.to_string(),
            pkg_slug: self.pkg_slug,
            is_stdlib: self.is_stdlib,
            common_pkg_name,
            common_types: self.common_types,
            panics: self.panics,
            crates: self.crates,
        }
    }
}

fn local_type_path(def: &LocalTypeDef) -> TypePath {
    TypePath::new(
        def.namespace
            .iter()
            .map(|n| n.as_str().to_string())
            .collect(),
        def.name.as_str().to_string(),
    )
}

fn dotted_ns_name(ns: &[Name], name: &Name) -> String {
    if ns.is_empty() {
        name.as_str().to_string()
    } else {
        let mut s = String::new();
        for seg in ns {
            s.push_str(seg.as_str());
            s.push('.');
        }
        s.push_str(name.as_str());
        s
    }
}

fn dep_package_name(loc: &Locator, meta: &BcuMeta) -> String {
    if let Some(name) = &meta.claimed.name {
        return name.clone();
    }
    match loc {
        Locator::Prelude(lp) => lp.manifest_name().to_string(),
        Locator::Direct { edge, .. } => edge.as_str().to_string(),
        Locator::Transitive { digest } => mangle_package_id(None, digest),
    }
}

/// Match `baml_sdkgen_types/src/routing.rs`: core language packages (`baml`, `ai`,
/// `reflect`) sit at the bindings root; all other dependencies sit under `vendor/<pkg>`.
fn dep_root_modules(self_pkg_name: &str, loc: &Locator, meta: &BcuMeta) -> Vec<String> {
    let dep_name = dep_package_name(loc, meta);
    if let Locator::Prelude(lp) = loc {
        if matches!(
            lp,
            LangPackage::Baml | LangPackage::Ai | LangPackage::Reflect
        ) && dep_name != self_pkg_name
        {
            return vec![dep_name];
        }
    }
    vec!["vendor".to_string(), dep_name]
}

fn flatten_throws_leaves<'a>(tmpl: &'a TyTemplate, out: &mut Vec<&'a TyTemplate>) {
    match tmpl {
        TyTemplate::Never => {}
        TyTemplate::Union(members) => {
            for m in members {
                flatten_throws_leaves(m, out);
            }
        }
        other => out.push(other),
    }
}

fn literal_to_planned(lit: &baml_type::Literal) -> Option<PlannedLiteral> {
    match lit {
        baml_type::Literal::String(s) => Some(PlannedLiteral::Str(s.clone())),
        baml_type::Literal::Int(i) => Some(PlannedLiteral::Int(*i)),
        baml_type::Literal::Bool(b) => Some(PlannedLiteral::Bool(*b)),
        baml_type::Literal::Float(_) | baml_type::Literal::Bigint(_) => None,
    }
}

fn is_json_wire_path<P>(wire: &QualifiedTypeName<P>) -> bool {
    if wire.name().as_str() != "json" {
        return false;
    }
    let ns = wire.namespace();
    ns.is_empty() || (ns.len() == 1 && ns[0].as_str() == "json")
}

fn extract_literal_set<'a, T>(
    members: &'a [T],
    mut inspect: impl FnMut(&'a T) -> Option<Option<&'a baml_type::Literal>>,
) -> Option<(Vec<PlannedLiteral>, bool)> {
    let mut lits = Vec::new();
    let mut has_null = false;
    for m in members {
        match inspect(m)? {
            None => has_null = true,
            Some(lit) => lits.push(literal_to_planned(lit)?),
        }
    }
    (!lits.is_empty()).then_some((lits, has_null))
}

fn extract_literal_set_from_template_union(
    members: &[TyTemplate],
) -> Option<(Vec<PlannedLiteral>, bool)> {
    extract_literal_set(members, |m| match m {
        TyTemplate::Null => Some(None),
        TyTemplate::Literal(lit, _) => Some(Some(lit)),
        _ => None,
    })
}

fn extract_literal_set_from_wire_union<N: Head>(
    members: &[Ty<N>],
) -> Option<(Vec<PlannedLiteral>, bool)> {
    extract_literal_set(members, |m| match m {
        Ty::Null => Some(None),
        Ty::Literal(lit, _) => Some(Some(lit)),
        _ => None,
    })
}

fn extract_literal_set_from_wire_ty(ty: &Ty<WireName>) -> Option<(Vec<PlannedLiteral>, bool)> {
    match ty {
        Ty::Literal(lit, _) => Some((vec![literal_to_planned(lit)?], false)),
        Ty::Union(members) => extract_literal_set_from_wire_union(members),
        _ => None,
    }
}

fn canonical_literal_key(lits: &[PlannedLiteral]) -> Vec<PlannedLiteral> {
    let mut key = lits.to_vec();
    key.sort();
    key.dedup();
    key
}

fn variant_name_for_literal(lit: &PlannedLiteral) -> String {
    match lit {
        PlannedLiteral::Int(v) => {
            if *v < 0 {
                format!("Neg{}", v.unsigned_abs())
            } else {
                format!("V{v}")
            }
        }
        PlannedLiteral::Bool(true) => "True".to_string(),
        PlannedLiteral::Bool(false) => "False".to_string(),
        PlannedLiteral::Str(s) => {
            if s.is_empty() {
                return "Empty".to_string();
            }
            let mut expanded = String::with_capacity(s.len() + 8);
            for ch in s.chars() {
                match ch {
                    '+' => expanded.push_str("_plus_"),
                    '*' => expanded.push_str("_star_"),
                    '/' => expanded.push_str("_slash_"),
                    other if other.is_ascii_alphanumeric() => expanded.push(other),
                    _ => expanded.push('_'),
                }
            }
            let pascal = to_pascal_case(&expanded);
            if pascal.is_empty() {
                "Lit".to_string()
            } else if pascal.as_bytes()[0].is_ascii_digit() {
                format!("V{pascal}")
            } else {
                pascal
            }
        }
    }
}

fn collect_trait_same_crate_rust_classes(
    owner: &TraitOwner,
    methods: &[PlannedRustFn],
) -> BTreeMap<TypePath, String> {
    let enclosing = match owner {
        TraitOwner::Class {
            path,
            is_rust_class: true,
        } => Some(path),
        _ => None,
    };
    let mut paths: BTreeSet<TypePath> = BTreeSet::new();
    for m in methods {
        if m.mode.is_gc() {
            continue;
        }
        for p in &m.params {
            collect_rust_classes_in_ty(&p.ty, enclosing, &mut paths);
        }
        if !m.returns_own_rust_class {
            collect_rust_classes_in_ty(&m.return_ty, enclosing, &mut paths);
        }
        if let ThrowsPlan::Single(t) = &m.throws {
            collect_rust_classes_in_ty(t, enclosing, &mut paths);
        }
    }
    if paths.is_empty() {
        return BTreeMap::new();
    }

    let mut short_counts: HashMap<String, usize> = HashMap::new();
    for path in &paths {
        *short_counts.entry(to_pascal_case(&path.name)).or_default() += 1;
    }

    let mut used: HashSet<String> = HashSet::new();
    let mut result = BTreeMap::new();
    for path in paths {
        let short = to_pascal_case(&path.name);
        let mut assoc = if short_counts.get(&short).copied().unwrap_or(0) == 1 {
            short
        } else {
            let mut parts: Vec<String> = path.modules.iter().map(|m| to_pascal_case(m)).collect();
            parts.push(to_pascal_case(&path.name));
            parts.join("")
        };
        while !used.insert(assoc.clone()) {
            assoc.push('_');
        }
        result.insert(path, assoc);
    }
    result
}

fn collect_rust_classes_in_ty(
    ty: &PlannedTy,
    enclosing: Option<&TypePath>,
    out: &mut BTreeSet<TypePath>,
) {
    match ty {
        PlannedTy::Class {
            path,
            is_rust_class: true,
            ..
        } => {
            if enclosing != Some(path) {
                out.insert(path.clone());
            }
        }
        PlannedTy::Class {
            is_rust_class: false,
            owned_rust_class_params,
            ..
        }
        | PlannedTy::ConcreteUnion {
            owned_rust_class_params,
            ..
        } => {
            for rc in owned_rust_class_params {
                if enclosing != Some(rc) {
                    out.insert(rc.clone());
                }
            }
        }
        PlannedTy::List(inner) | PlannedTy::Option(inner) => {
            collect_rust_classes_in_ty(inner, enclosing, out);
        }
        PlannedTy::Map { key, value } => {
            collect_rust_classes_in_ty(key, enclosing, out);
            collect_rust_classes_in_ty(value, enclosing, out);
        }
        PlannedTy::Tuple(elems) => {
            for e in elems {
                collect_rust_classes_in_ty(e, enclosing, out);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum UnionDiscKey {
    Int,
    Float,
    Bool,
    String,
    Bytes,
    Bigint,
    Enum(TypePath),
    Class(TypePath),
    List,
    Map,
    Tuple(usize),
}

fn flatten_template_union<'a>(members: &'a [TyTemplate], out: &mut Vec<&'a TyTemplate>) {
    for m in members {
        match m {
            TyTemplate::Union(inner) => flatten_template_union(inner, out),
            TyTemplate::Never => {}
            _ => out.push(m),
        }
    }
}

fn flatten_wire_union<'a, N: Head>(members: &'a [Ty<N>], out: &mut Vec<&'a Ty<N>>) {
    for m in members {
        match m {
            Ty::Union(inner) => flatten_wire_union(inner, out),
            Ty::Never => {}
            _ => out.push(m),
        }
    }
}

fn owned_fields(fields: &[(String, PlannedTy)]) -> Vec<OwnedField> {
    fields
        .iter()
        .map(|(name, ty)| OwnedField {
            name: name.clone(),
            ty: ty.clone(),
            boxed: false,
        })
        .collect()
}

fn collect_type_paths_in_ty(ty: &PlannedTy, f: &mut impl FnMut(&TypePath)) {
    match ty {
        PlannedTy::Enum { path: p, .. } | PlannedTy::LiteralEnum(p) | PlannedTy::LiteralUnit(p) => {
            f(p);
        }
        PlannedTy::Class {
            path,
            owned_rust_class_params,
            ..
        }
        | PlannedTy::ConcreteUnion {
            path,
            owned_rust_class_params,
            ..
        } => {
            f(path);
            for rc in owned_rust_class_params {
                f(rc);
            }
        }
        PlannedTy::List(inner) | PlannedTy::Option(inner) => collect_type_paths_in_ty(inner, f),
        PlannedTy::Map { key, value } => {
            collect_type_paths_in_ty(key, f);
            collect_type_paths_in_ty(value, f);
        }
        PlannedTy::Tuple(elems) => {
            for e in elems {
                collect_type_paths_in_ty(e, f);
            }
        }
        PlannedTy::Func { params, ret } => {
            for p in params {
                collect_type_paths_in_ty(p, f);
            }
            collect_type_paths_in_ty(ret, f);
        }
        PlannedTy::Int
        | PlannedTy::Float
        | PlannedTy::Bool
        | PlannedTy::Null
        | PlannedTy::Never
        | PlannedTy::String
        | PlannedTy::Uint8Array
        | PlannedTy::Bigint
        | PlannedTy::Json
        | PlannedTy::TypeHandle
        | PlannedTy::Any => {}
    }
}

#[allow(dead_code)]
fn _assert_local_class_decl_used(_: &LocalClassDecl) {}

#[cfg(test)]
mod tests {
    use baml_base::{ClaimedIdentity, RustDirectives};
    use baml_bcu::{
        ExportedFieldAttrs, FunctionThrowSets, LocalFunc, PackageInterface, SymbolTable,
        mir::{BuiltinKind, CallLayout, FunctionOrigin, MirFunction},
    };
    use baml_type::ParamTy;
    use indexmap::IndexMap;

    use super::{PlannedTy as P, *};

    type WireExport = (Name, ExportedType<WireName>);

    fn test_opts() -> CodegenOptions {
        CodegenOptions {
            runtime_dep: crate::RuntimeDepSpec::Version("0.0.0".to_string()),
            external_crates: BTreeSet::new(),
            emit_scaffolds: false,
            implicit_gc_fallback: false,
            lang_package: None,
        }
    }

    fn empty_bcu(dependencies: Vec<Locator>) -> BcuModule {
        BcuModule {
            meta_digest: Digest::default(),
            compiler_version: "0.0.0-test".to_string(),
            dependencies,
            files: Vec::new(),
            file_line_starts: Vec::new(),
            foreign_file_owners: Vec::new(),
            type_defs: SymbolTable::new(),
            globals: SymbolTable::new(),
            funcs: SymbolTable::new(),
            impl_rules: Vec::new(),
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
            well_known_types: Vec::new(),
        }
    }

    fn own(name: &str) -> WireName {
        WireName::own(vec![], Name::new(name))
    }

    fn dep_ref(slot: u32, name: &str) -> WireName {
        WireName::qualified(DepSlot(slot), vec![], Name::new(name))
    }

    fn t_var() -> Ty<WireName> {
        Ty::TypeVar(ParamTy::new(0, Name::new("T")))
    }

    fn list(inner: Ty<WireName>) -> Ty<WireName> {
        Ty::List(Box::new(inner))
    }

    fn tuple(elems: impl Into<Box<[Ty<WireName>]>>) -> Ty<WireName> {
        Ty::Tuple(elems.into())
    }

    fn union(members: impl Into<Box<[Ty<WireName>]>>) -> Ty<WireName> {
        Ty::Union(members.into())
    }

    fn alias(wire: WireName) -> Ty<WireName> {
        Ty::TypeAlias(wire)
    }

    fn app(wire: WireName, arg: Ty<WireName>) -> Ty<WireName> {
        Ty::GenericTypeAlias(wire, Box::new([arg]))
    }

    fn dep_alias_qtn(qtn: WireName, params: Vec<ParamTy>, resolved: Ty<WireName>) -> WireExport {
        let generic_param_bounds = vec![Vec::new(); params.len()];
        (
            qtn.name().clone(),
            ExportedType::TypeAlias {
                qtn,
                generic_params: params,
                generic_param_bounds,
                resolved,
            },
        )
    }

    fn dep_alias(name: &str, resolved: Ty<WireName>) -> WireExport {
        dep_alias_qtn(own(name), Vec::new(), resolved)
    }

    fn dep_gen(name: &str, resolved: Ty<WireName>) -> WireExport {
        dep_alias_qtn(own(name), vec![ParamTy::new(0, Name::new("T"))], resolved)
    }

    fn dep_class(
        name: &str,
        fields: impl IntoIterator<Item = (&'static str, Ty<WireName>)>,
    ) -> WireExport {
        let fields = fields
            .into_iter()
            .map(|(f, ty)| (Name::new(f), ty, ExportedFieldAttrs::default()))
            .collect();
        (
            Name::new(name),
            ExportedType::Class {
                qtn: own(name),
                body: ExportedClassBody::Fields(fields),
                methods: Vec::new(),
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                is_panic: false,
            },
        )
    }

    fn loc_for(meta: &BcuMeta) -> Locator {
        match meta.claimed.name.as_deref() {
            Some("baml") => Locator::Prelude(LangPackage::Baml),
            Some(edge) => Locator::Direct {
                edge: Name::new(edge),
                digest: meta.payload_digest(),
            },
            None => panic!("test dep meta must have claimed.name"),
        }
    }

    fn dep_meta(
        name: &str,
        ns: &[&str],
        deps: &[&BcuMeta],
        items: impl IntoIterator<Item = WireExport>,
    ) -> BcuMeta {
        let mut types = IndexMap::new();
        types.insert(
            ns.iter().map(|s| Name::new(*s)).collect(),
            items.into_iter().collect(),
        );
        BcuMeta {
            claimed: ClaimedIdentity {
                name: Some(name.to_string()),
                ..ClaimedIdentity::default()
            },
            compiler_version: "0.0.0-test".to_string(),
            dependencies: deps.iter().map(|m| loc_for(m)).collect(),
            rows: PackageInterface {
                types,
                functions: IndexMap::new(),
                values: IndexMap::new(),
                throw_sets: FunctionThrowSets::default(),
                namespaces: BTreeSet::new(),
                impls: Vec::new(),
                reexports: IndexMap::new(),
            },
        }
    }

    fn plan_from_deps(pkg_name: &str, metas: &[&BcuMeta]) -> RustWorkspacePlan {
        let bcu = empty_bcu(metas.iter().map(|m| loc_for(m)).collect());
        let opts = test_opts();
        let mut planner = Planner::new(pkg_name, &bcu, metas, &opts);
        planner.collect_all_types();
        planner.compute_owned_eligibility();
        planner.finish()
    }

    fn vendor_path(dep: &str, name: &str) -> TypePath {
        TypePath::new(vec!["vendor".into(), dep.into()], name.into())
    }

    fn class_fields(
        plan: &RustWorkspacePlan,
        dep: &str,
        cls: &str,
        expect_owned: bool,
    ) -> Vec<(String, P)> {
        let PlannedTypeDef::Class {
            owned_fields,
            alloc_fields,
            ..
        } = plan
            .common_types
            .get(&vendor_path(dep, cls))
            .unwrap_or_else(|| panic!("{dep}.{cls} planned"))
        else {
            panic!("{dep}.{cls} should be a class");
        };
        if expect_owned {
            let fields = owned_fields
                .as_deref()
                .unwrap_or_else(|| panic!("{dep}.{cls} should be owned-eligible"));
            let field = |f: &OwnedField| (f.name.clone(), f.ty.clone());
            fields.iter().map(field).collect()
        } else {
            assert!(
                owned_fields.is_none(),
                "{dep}.{cls} must not be owned-eligible"
            );
            alloc_fields.clone().expect("alloc_fields")
        }
    }

    fn assert_field_slice(actual: &[(String, P)], expected: &[(&str, P)]) {
        let exp: Vec<_> = expected
            .iter()
            .map(|(n, ty)| ((*n).into(), ty.clone()))
            .collect();
        assert_eq!(actual, exp);
    }

    fn assert_fields(
        plan: &RustWorkspacePlan,
        dep: &str,
        cls: &str,
        expect_owned: bool,
        expected: &[(&str, P)],
    ) {
        assert_field_slice(&class_fields(plan, dep, cls, expect_owned), expected);
    }

    #[test]
    fn imported_generic_and_ordinary_alias_expansion() {
        let (mut deep_wire, mut deep_planned) = (app(own("Id"), Ty::Int), P::Int);
        for _ in 0..40 {
            deep_wire = list(deep_wire);
            deep_planned = P::List(Box::new(deep_planned));
        }

        // Dep B (`lib_b`): class `Tag`, ordinary `RemoteNum`, generic `Pair<T>`, cyclic `Tree<T>`.
        let meta_b = dep_meta(
            "lib_b",
            &[],
            &[],
            [
                dep_class("Tag", [("label", Ty::String)]),
                dep_alias("RemoteNum", Ty::Int),
                dep_gen(
                    "Pair",
                    tuple([t_var(), Ty::Class(own("Tag"), Box::new([]))]),
                ),
                dep_gen("Tree", union([t_var(), list(app(own("Tree"), t_var()))])),
            ],
        );

        // Dep A (`lib_a`, depends on `lib_b` at DepSlot(1)): covers same-dep & cross-dep generic
        // aliases, ordinary aliases inside generic bodies, union dedup & ambiguity, finite nested
        // `Opt<Opt<int>>` / `Box<Box<string>>`, 40-level list nesting, and cyclic generic alias.
        let meta_a = dep_meta(
            "lib_a",
            &[],
            &[&meta_b],
            [
                dep_alias("Num", Ty::Int),
                dep_gen("Id", t_var()),
                dep_gen("Items", list(t_var())),
                dep_gen("Opt", union([t_var(), Ty::Null])),
                dep_gen("Box", list(t_var())),
                dep_gen("LocalPair", tuple([alias(own("Num")), t_var()])),
                dep_gen(
                    "CrossPair",
                    tuple([alias(dep_ref(1, "RemoteNum")), t_var()]),
                ),
                dep_class("Inner", [("n", Ty::Int)]),
                dep_class(
                    "Holder",
                    [
                        ("values", app(own("Items"), Ty::Int)),
                        (
                            "pair",
                            app(dep_ref(1, "Pair"), Ty::Class(own("Inner"), Box::new([]))),
                        ),
                        ("local_pair", app(own("LocalPair"), Ty::String)),
                        ("cross_pair", app(own("CrossPair"), Ty::Bool)),
                        ("direct_num", alias(own("Num"))),
                        ("same", union([app(own("Id"), Ty::Int), Ty::Int])),
                        ("opt_opt", app(own("Opt"), app(own("Opt"), Ty::Int))),
                        ("box_box", app(own("Box"), app(own("Box"), Ty::String))),
                        ("deep", deep_wire),
                    ],
                ),
                dep_class(
                    "AmbiguousHolder",
                    [(
                        "lists",
                        union([app(own("Id"), list(Ty::Int)), list(Ty::String)]),
                    )],
                ),
                dep_class("CyclicHolder", [("tree", app(dep_ref(1, "Tree"), Ty::Int))]),
            ],
        );

        let plan = plan_from_deps("app", &[&meta_a, &meta_b]);
        let owned = class_fields(&plan, "lib_a", "Holder", true);
        assert_eq!(owned.len(), 9);
        assert_eq!(owned[0], ("values".into(), P::List(Box::new(P::Int))));
        assert_eq!(owned[1].0, "pair");
        let P::Tuple(pair_elems) = &owned[1].1 else {
            panic!("pair should lower to Tuple, got {:?}", owned[1].1);
        };
        assert_eq!(pair_elems.len(), 2);
        assert!(matches!(
            &pair_elems[0],
            P::Class { path, has_owned: true, .. } if path == &vendor_path("lib_a", "Inner")
        ));
        assert!(matches!(
            &pair_elems[1],
            P::Class { path, has_owned: true, .. } if path == &vendor_path("lib_b", "Tag")
        ));
        assert_field_slice(
            &owned[2..],
            &[
                ("local_pair", P::Tuple(vec![P::Int, P::String])),
                ("cross_pair", P::Tuple(vec![P::Int, P::Bool])),
                ("direct_num", P::Int),
                ("same", P::Int),
                ("opt_opt", P::Option(Box::new(P::Int))),
                ("box_box", P::List(Box::new(P::List(Box::new(P::String))))),
                ("deep", deep_planned),
            ],
        );

        assert_fields(
            &plan,
            "lib_a",
            "AmbiguousHolder",
            false,
            &[("lists", P::Any)],
        );
        assert_fields(&plan, "lib_a", "CyclicHolder", false, &[("tree", P::Any)]);
    }

    #[test]
    fn imported_acyclic_alias_chain_longer_than_32_resolves_to_owned() {
        let mut items = Vec::with_capacity(81);
        for i in 0..40 {
            let g = if i == 39 {
                t_var()
            } else {
                app(own(&format!("G{}", i + 1)), t_var())
            };
            items.push(dep_gen(&format!("G{i}"), g));
            let a = if i == 39 {
                Ty::Int
            } else {
                alias(own(&format!("A{}", i + 1)))
            };
            items.push(dep_alias(&format!("A{i}"), a));
        }
        items.push(dep_class(
            "ChainHolder",
            [
                ("generic_chain", app(own("G0"), Ty::Int)),
                ("ordinary_chain", alias(own("A0"))),
            ],
        ));
        let meta = dep_meta("lib_chain", &[], &[], items);

        // Local `rust function` taking `lib_chain.ChainHolder` with `implicit_gc_fallback = false`:
        // must succeed in owned mode, not `RequiresGcDirective`.
        let mut bcu = empty_bcu(vec![loc_for(&meta)]);
        bcu.type_defs =
            SymbolTable::from_parts(Vec::new(), vec![TypeDefRef::new(dep_ref(1, "ChainHolder"))]);
        bcu.funcs = SymbolTable::from_parts(
            vec![LocalFunc {
                key: FuncKey::Free(own("take_chain")),
                file: None,
                body: MirFunction {
                    arity: 1,
                    span: None,
                    kind: MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: None,
                        rust: Some(RustFnMeta {
                            crate_name: None,
                            directives: RustDirectives::NONE,
                        }),
                    },
                    lambdas: Vec::new(),
                    synthetic: None,
                    scoped_type_params: Vec::new(),
                    layout: CallLayout::default(),
                    signature: Some(RuntimeSignature {
                        param_names: vec!["h".to_string()],
                        param_types: vec![TyTemplate::Class(TypeDefId::new(0), Box::new([]))],
                        param_has_default: vec![false],
                        return_type: TyTemplate::Int,
                        throws_type: TyTemplate::Never,
                        docstring: None,
                        display_type_params: Vec::new(),
                        type_param_names: Vec::new(),
                        generic_param_bounds: Vec::new(),
                        display_param_types: Vec::new(),
                        display_return_type: String::new(),
                    }),
                    origin: FunctionOrigin::default(),
                    body_meta: None,
                    trace_passthrough: false,
                    has_trace_hook: false,
                    inline_scopes: Vec::new(),
                },
            }],
            Vec::new(),
        );

        let plan = build_plan("app", &bcu, &[&meta], &test_opts())
            .expect("40-alias chain must plan in owned mode without RequiresGcDirective");
        assert_fields(
            &plan,
            "lib_chain",
            "ChainHolder",
            true,
            &[("generic_chain", P::Int), ("ordinary_chain", P::Int)],
        );
        assert_eq!(
            plan.crates[DEFAULT_CRATE_NAME].traits[0].methods[0].mode,
            CallMode::OwnedSync { bare_scalar: false }
        );
    }

    #[test]
    fn imported_builtin_json_and_recursive_ordinary_aliases_handled_safely() {
        let json_qtn =
            WireName::qualified(DepSlot::SELF, vec![Name::new("json")], Name::new("json"));
        let baml_meta = dep_meta(
            "baml",
            &["json"],
            &[],
            [dep_alias_qtn(
                json_qtn.clone(),
                vec![],
                union([
                    Ty::Int,
                    Ty::Float,
                    Ty::String,
                    Ty::Bool,
                    Ty::Null,
                    list(alias(json_qtn.clone())),
                    Ty::Map {
                        key: Box::new(Ty::String),
                        value: Box::new(alias(json_qtn)),
                    },
                ]),
            )],
        );
        let baml_json = WireName::qualified(DepSlot(1), vec![Name::new("json")], Name::new("json"));
        let meta_r = dep_meta(
            "lib_r",
            &[],
            &[&baml_meta],
            [
                dep_alias("MyJson", alias(baml_json.clone())),
                dep_gen("JsonPair", tuple([alias(baml_json.clone()), t_var()])),
                dep_alias("RecTree", union([Ty::Int, list(alias(own("RecTree")))])),
                dep_alias(
                    "NullableRecTree",
                    union([Ty::Int, Ty::Null, list(alias(own("NullableRecTree")))]),
                ),
                dep_alias("MutA", tuple([Ty::Int, alias(own("MutB"))])),
                dep_alias("MutB", tuple([Ty::String, alias(own("MutA"))])),
                dep_gen("NonRegular", app(own("NonRegular"), list(t_var()))),
                dep_class(
                    "JsonHolder",
                    [
                        ("raw", alias(baml_json)),
                        ("aliased", alias(own("MyJson"))),
                        ("pair", app(own("JsonPair"), Ty::String)),
                    ],
                ),
                dep_class(
                    "RecHolder",
                    [
                        ("tree", alias(own("RecTree"))),
                        ("nullable_tree", alias(own("NullableRecTree"))),
                        ("mutual", alias(own("MutA"))),
                        ("non_regular", app(own("NonRegular"), Ty::Int)),
                    ],
                ),
            ],
        );

        // User package (`!is_stdlib`): built-in JSON stays owned `P::Json`;
        // recursive ordinary and non-regular generic aliases stay non-owned `P::Any`.
        let plan = plan_from_deps("app", &[&baml_meta, &meta_r]);
        assert_fields(
            &plan,
            "lib_r",
            "JsonHolder",
            true,
            &[
                ("raw", P::Json),
                ("aliased", P::Json),
                ("pair", P::Tuple(vec![P::Json, P::String])),
            ],
        );
        assert_fields(
            &plan,
            "lib_r",
            "RecHolder",
            false,
            &[
                ("tree", P::Any),
                ("nullable_tree", P::Any),
                ("mutual", P::Any),
                ("non_regular", P::Any),
            ],
        );

        // Stdlib package (`is_stdlib == true`): built-in JSON must not expand into `Option<Any>`.
        let stdlib_plan = plan_from_deps("ai", &[&baml_meta, &meta_r]);
        assert_fields(
            &stdlib_plan,
            "lib_r",
            "JsonHolder",
            false,
            &[
                ("raw", P::Any),
                ("aliased", P::Any),
                ("pair", P::Tuple(vec![P::Any, P::String])),
            ],
        );
    }
}
