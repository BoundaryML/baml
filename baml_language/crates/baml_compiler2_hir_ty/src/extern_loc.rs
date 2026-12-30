//! The External lane of [`DeclRef`]: identity for declarations a package
//! exports WITHOUT source.
//!
//! A package served from its compiler interface (a runtime mount, the
//! precompiled stdlib in a runtime compile, later a cached dependency) has
//! ROWS, not items: the `ExportedFunction` / `ExportedImpl` rows of its
//! [`PackageInterface`](crate::package_interface::PackageInterface). A row
//! gets an INTERNED identity, minted ONCE from the lookup key by the mint
//! fns at the bottom of this module; everything after compares ids and reads
//! the row through [`extern_function_row`], which is TOTAL — a minted loc
//! came from a row in this revision's interface input, so a miss is an
//! internal error, never a silent "not a member". Every fact of the row is
//! read off that one query — there are no per-field accessors to drift.
//!
//! The lane is keyed on the ROOT, never on a root kind: trust facts (a row's
//! `linkability`, `builtin_kind`) stay row data read by the existing gates,
//! so a cached external dependency served from its interface rides the same
//! lane as a runtime mount. The `extern_*` mints do not consult
//! `is_served_from_interface` either — that gate belongs to the resolution
//! LADDER that decides which lane to ask first; the `mounted_*` mints apply
//! it for ladders that must never answer a source item with an extern loc.

use std::borrow::Cow;

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    contributions::Definition,
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, TypeAliasLoc},
    package::is_served_from_interface,
};
use baml_type::{
    DeclName, ParamTy,
    interned::{ClosedInterface, ClosedTy},
};
use rustc_hash::FxHashMap;

use crate::{
    callable::{ExternalCallTarget, FunctionSignatureTy},
    impls::ImplHeader,
    package_interface::{
        ExportedAssociatedType, ExportedClassBody, ExportedFieldAttrs, ExportedFunction,
        ExportedImpl, ExportedType, ExportedValue, defining_head, exported_function_head,
        mounted_interface, mounted_type_row, package_interface,
    },
    render::{Spell, Viewpoint},
};

/// A function by provenance: a source item or an exported row.
pub type FunctionRef<'db> = DeclRef<FunctionLoc<'db>, ExternFunctionLoc<'db>>;
/// A class, wherever it is declared.
pub type ClassRef<'db> = DeclRef<ClassLoc<'db>, ExternClassLoc<'db>>;
/// An enum, wherever it is declared.
pub type EnumRef<'db> = DeclRef<EnumLoc<'db>, ExternEnumLoc<'db>>;
/// An interface, wherever it is declared.
pub type InterfaceRef<'db> = DeclRef<InterfaceLoc<'db>, ExternInterfaceLoc<'db>>;
/// A type alias, wherever it is declared. An alias is transparent (its
/// name is a spelling device, never an identity — `TYPE_SYSTEM.md`), so the
/// ref identifies the DECLARATION for enumeration and value reads only.
pub type AliasRef<'db> = DeclRef<TypeAliasLoc<'db>, ExternTypeAliasLoc<'db>>;
/// A global variable, wherever it is
/// declared: in a package checked here, or in one served from its interface.
pub type GlobalRef<'db> = DeclRef<baml_compiler2_hir::loc::LetLoc<'db>, ExternLetLoc<'db>>;
/// An `implements` block, wherever it is declared.
pub type ImplRef<'db> = DeclRef<ImplLoc<'db>, ExternImplLoc<'db>>;

/// A top-level declaration, wherever it is declared: the provenance-total
/// twin of hir's [`Definition`] — a source item, or a served package's row by
/// the identity of its defining declaration.
pub type DefinitionRef<'db> = DeclRef<Definition<'db>, ExternDefinition<'db>>;

/// A declaration served from a package interface, by the identity of its
/// row — the External twin of [`Definition`]. A top-level `let` is
/// not one of these: its identity is an [`ExternLetLoc`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExternDefinition<'db> {
    Class(ExternClassLoc<'db>),
    Enum(ExternEnumLoc<'db>),
    Interface(ExternInterfaceLoc<'db>),
    TypeAlias(ExternTypeAliasLoc<'db>),
    Function(ExternFunctionLoc<'db>),
}

impl<'db> ExternDefinition<'db> {
    /// The declaration's item name.
    pub fn name(self, db: &'db dyn baml_compiler2_hir::Db) -> Name {
        match self {
            Self::Function(loc) => extern_function_row(db, loc).name.clone(),
            _ => self.declared_at(db).name().clone(),
        }
    }

    /// The declaration the definition lives under: a type's own head; a
    /// function's item head (its owning class or interface for a method).
    /// The root is the defining package, the namespace where it is declared.
    pub fn declared_at(self, db: &'db dyn baml_compiler2_hir::Db) -> DeclName {
        match self {
            Self::Class(loc) => loc.head(db).clone(),
            Self::Enum(loc) => loc.head(db).clone(),
            Self::Interface(loc) => loc.head(db).clone(),
            Self::TypeAlias(loc) => loc.head(db).clone(),
            Self::Function(loc) => target_head(&extern_function_row(db, loc).target).clone(),
        }
    }
}

/// The item head a call target is addressed under.
fn target_head(target: &ExternalCallTarget) -> &DeclName {
    match target {
        ExternalCallTarget::Free { function } => function,
        ExternalCallTarget::Method { class, .. } => class,
        ExternalCallTarget::Interface { interface, .. } => interface,
    }
}

/// The declaration a served package exports at `namespace.name`, by the
/// identity of its DEFINING row (a re-export names it in another package):
/// a type row of any kind, else the free function. `None` when `root` is not
/// served from its interface or exports no such name.
pub fn extern_definition_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternDefinition<'db>> {
    if !is_served_from_interface(db, root) {
        return None;
    }
    let head = defining_head(
        db,
        DeclName::in_root(root, namespace.to_vec(), name.clone()),
    );
    // Ungated: a re-export may name a package that is not itself served.
    Some(match type_row_at(db, &head) {
        Some(ExportedType::Class { .. }) => ExternDefinition::Class(ExternClassLoc::new(db, head)),
        Some(ExportedType::Enum { .. }) => ExternDefinition::Enum(ExternEnumLoc::new(db, head)),
        Some(ExportedType::Interface { .. }) => {
            ExternDefinition::Interface(ExternInterfaceLoc::new(db, head))
        }
        Some(ExportedType::TypeAlias { .. }) => {
            ExternDefinition::TypeAlias(ExternTypeAliasLoc::new(db, head))
        }
        None => ExternDefinition::Function(extern_function_named(db, root, namespace, name)?),
    })
}

// ── Type rows ────────────────────────────────────────────────────────────────
//
// A type row is addressed by its head — the one lane-uniform identity types
// already have — but as an INTERNED loc minted only from a row that exists,
// so that a `DeclName` fabricated anywhere (`DeclName::in_root(..)`) cannot
// pose as a declaration. One total read per kind hands the whole row back.

/// The identity of an exported class row.
#[salsa::interned(debug)]
pub struct ExternClassLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported enum row.
#[salsa::interned(debug)]
pub struct ExternEnumLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported interface row.
#[salsa::interned(debug)]
pub struct ExternInterfaceLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported type-alias row.
#[salsa::interned(debug)]
pub struct ExternTypeAliasLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported top-level binding row: a global variable or a
/// client of a package served from its interface.
#[salsa::interned(debug)]
pub struct ExternLetLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The top-level binding `namespace.name` of a package served from its
/// interface, if the package exports one there.
pub fn mounted_let_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternLetLoc<'db>> {
    mounted_interface(db, root)?.lookup_value(namespace, name)?;
    Some(ExternLetLoc::new(
        db,
        DeclName::in_root(root, namespace.to_vec(), name.clone()),
    ))
}

/// The exported row an [`ExternLetLoc`] was minted from.
pub fn extern_let_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: ExternLetLoc<'db>,
) -> &'db ExportedValue {
    let head = binding.head(db);
    package_interface(db, head.root())
        .lookup_value(head.namespace(), head.name())
        .unwrap_or_else(|| no_row("value", head))
}

/// An exported class row, borrowed whole from the package interface. A row
/// is data only: its identity is the loc it was read through, never a field
/// the blob controls.
#[derive(Clone, Copy)]
pub struct ClassRow<'db> {
    pub body: &'db ClassRowBody,
    pub methods: &'db [ExportedFunction],
    pub generic_params: &'db [ParamTy],
    pub generic_param_bounds: &'db [Vec<baml_type::Interface>],
    pub is_panic: bool,
}

/// What an extern class holds: its fields, or the `rust class` kind of the
/// Rust-owned state in their place.
pub type ClassRowBody = ExportedClassBody;

/// An exported enum row, borrowed whole from the package interface. Data
/// only, as [`ClassRow`].
#[derive(Clone, Copy)]
pub struct EnumRow<'db> {
    pub variants: &'db [Name],
}

/// An exported interface row, borrowed whole from the package interface.
/// Data only, as [`ClassRow`].
#[derive(Clone, Copy)]
pub struct InterfaceRow<'db> {
    pub self_param: &'db ParamTy,
    pub generic_params: &'db [ParamTy],
    pub param_bounds: &'db [Vec<baml_type::Interface>],
    pub requires: &'db [baml_type::Interface],
    pub associated_types: &'db [ExportedAssociatedType],
    pub fields: &'db [(Name, baml_type::Ty, ExportedFieldAttrs)],
    pub required_methods: &'db [ExportedFunction],
    pub default_methods: &'db [ExportedFunction],
    pub in_class_only: bool,
}

/// The end of every total read: a loc is minted only from a row in the
/// current revision's package interface, so a miss is a compiler bug.
fn no_row(kind: &str, address: &dyn std::fmt::Debug) -> ! {
    panic!(
        "internal error: no exported {kind} row at {address:?}; an extern loc is minted only from \
         a row in the current revision's package interface"
    )
}

/// The row `class` names. TOTAL, as [`extern_function_row`].
pub fn extern_class_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ExternClassLoc<'db>,
) -> ClassRow<'db> {
    class_row_at(db, class.head(db))
}

fn class_row_at<'db>(db: &'db dyn baml_compiler2_hir::Db, head: &DeclName) -> ClassRow<'db> {
    let Some(ExportedType::Class {
        body,
        methods,
        generic_params,
        generic_param_bounds,
        is_panic,
        ..
    }) = type_row_at(db, head)
    else {
        no_row("class", head)
    };
    ClassRow {
        body,
        methods,
        generic_params,
        generic_param_bounds,
        is_panic: *is_panic,
    }
}

/// The row `enum_loc` names. TOTAL, as [`extern_function_row`].
pub fn extern_enum_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: ExternEnumLoc<'db>,
) -> EnumRow<'db> {
    let head = enum_loc.head(db);
    let Some(ExportedType::Enum { variants, .. }) = type_row_at(db, head) else {
        no_row("enum", head)
    };
    EnumRow { variants }
}

/// The row `interface` names. TOTAL, as [`extern_function_row`].
pub fn extern_interface_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: ExternInterfaceLoc<'db>,
) -> InterfaceRow<'db> {
    interface_row_at(db, interface.head(db))
}

fn interface_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> InterfaceRow<'db> {
    let Some(ExportedType::Interface {
        self_param,
        generic_params,
        param_bounds,
        requires,
        associated_types,
        fields,
        required_methods,
        default_methods,
        in_class_only,
        ..
    }) = type_row_at(db, head)
    else {
        no_row("interface", head)
    };
    InterfaceRow {
        self_param,
        generic_params,
        param_bounds,
        requires,
        associated_types,
        fields,
        required_methods,
        default_methods,
        in_class_only: *in_class_only,
    }
}

/// The value the alias row `alias` names — already resolved by the
/// exporter (one level, as `crate::lower::type_alias_value` resolves a
/// source alias). TOTAL, as [`extern_function_row`].
pub fn extern_alias_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: ExternTypeAliasLoc<'db>,
) -> &'db baml_type::Ty {
    alias_row_at(db, alias.head(db)).1
}

/// The generic parameters declared on a mounted type alias row.
pub fn extern_alias_generic_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: ExternTypeAliasLoc<'db>,
) -> &'db [ParamTy] {
    alias_row_at(db, alias.head(db)).0
}

fn alias_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> (&'db [ParamTy], &'db baml_type::Ty) {
    let Some(ExportedType::TypeAlias {
        generic_params,
        resolved,
        ..
    }) = type_row_at(db, head)
    else {
        no_row("type alias", head)
    };
    (generic_params, resolved)
}

/// The class `head` names, if a package served from its interface exports it.
pub fn mounted_class_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternClassLoc<'db>> {
    matches!(mounted_type_row(db, head)?, ExportedType::Class { .. })
        .then(|| ExternClassLoc::new(db, head.clone()))
}

/// The enum `head` names, if a package served from its interface exports it.
pub fn mounted_enum_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternEnumLoc<'db>> {
    matches!(mounted_type_row(db, head)?, ExportedType::Enum { .. })
        .then(|| ExternEnumLoc::new(db, head.clone()))
}

/// The interface `head` names, if a package served from its interface
/// exports it.
pub fn mounted_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternInterfaceLoc<'db>> {
    matches!(mounted_type_row(db, head)?, ExportedType::Interface { .. })
        .then(|| ExternInterfaceLoc::new(db, head.clone()))
}

/// The type alias `head` names, if a package served from its interface
/// exports it.
pub fn mounted_alias_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternTypeAliasLoc<'db>> {
    matches!(mounted_type_row(db, head)?, ExportedType::TypeAlias { .. })
        .then(|| ExternTypeAliasLoc::new(db, head.clone()))
}

// ── Impl identity ────────────────────────────────────────────────────────────

/// An implementation block's identity: the address of its exported row,
/// spelled in `hir_ty`'s own vocabulary so a source block and its row
/// canonicalize to ONE value ([`impl_identity`] and
/// [`exported_impl_identity`] are the one canonicalizer) — the structural
/// twin of emit's `ImplCoherenceKey`.
///
/// A SPELLING key, and a conservative refinement of coherence's
/// equivalence — never an oracle for "are these the same impl?". Two blocks
/// with one identity are one impl (a duplicate: the degenerate overlap).
/// Two identities may still overlap — `Bar<int | string>` against
/// `Bar<string | int>`, an alias against its body — and only the overlap
/// engine ([`crate::coherence`]) decides that, at the source compile
/// (E0132). Import does not re-judge a served root's rows for overlap:
/// the identity is what the mount boundary can compare without the
/// normalization oracle, and a duplicate is refused there
/// (`ImportError::DuplicateImpl`).
/// What the key guarantees is the other direction: it carries every input
/// coherence discriminates on, so it never unifies two impls coherence
/// separates.
///
/// Parameter NAMES are canonicalized away: `ParamTy`'s equality includes
/// the name, and a written rename must not fork the identity, so every
/// `TypeVar` is respelled by its frame index. Each parameter's bound
/// conjunction is sorted by `ClosedInterface`'s `Ord` (a written reorder of
/// `A + B` cannot fork it either). The implemented INTERFACE's associated
/// bindings are EXCLUDED — they are outputs of a match, not inputs to
/// admissibility, and an impl header cannot carry one (`implement I<X = T>
/// for …` is E0001; asserted where the identity is built) — while the pins
/// inside a bound-side interface ride along, as inputs.
#[derive(Clone, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub struct ImplIdentity {
    /// The implemented interface's head.
    pub interface: DeclName,
    /// The interface's arguments, canonicalized.
    pub interface_args: Vec<ClosedTy>,
    /// The `for` target pattern, canonicalized.
    pub for_ty_pattern: ClosedTy,
    /// Per impl-frame parameter in frame order, that parameter's bounds,
    /// canonically sorted.
    pub bounds: Vec<Vec<ClosedInterface>>,
}

impl ImplIdentity {
    /// The impl frame the identity's types are written over: one parameter
    /// per frame slot, spelled as the canonicalization spells it, so a
    /// consumer lowering those types maps each type variable to its slot.
    pub fn frame(&self) -> Vec<ParamTy> {
        let frame: Vec<ParamTy> = (0..self.bounds.len())
            .map(|index| canonical_param(u32::try_from(index).expect("impl frames fit u32")))
            .collect();
        // An impl frame's parameters are its declared generics, numbered
        // `0..n` (`ParamTy::extend_frame`); every type variable the identity
        // carries is one of them.
        debug_assert!(
            std::iter::once(&self.for_ty_pattern)
                .chain(&self.interface_args)
                .map(ClosedTy::to_plain)
                .chain(
                    self.bounds
                        .iter()
                        .flatten()
                        .map(|bound| bound.to_plain().to_ty())
                )
                .all(|ty| baml_type::unify::all_typevars_within(&ty, &frame)),
            "a type variable of {self:?} is outside its impl frame"
        );
        frame
    }
}

/// The identity of an exported impl row: the same canonicalization as
/// [`impl_identity`], over the row's facts.
pub fn exported_impl_identity(row: &ExportedImpl) -> ImplIdentity {
    impl_identity(&crate::impls::exported_impl_facts(row))
}

/// The identity of a resolved impl header, from whichever lane it came.
pub fn impl_identity(header: &ImplHeader) -> ImplIdentity {
    let interface = header.interface.to_plain();
    debug_assert!(
        interface.associated_types.is_empty(),
        "an impl header carries no associated-type pins (E0001), so the identity drops none"
    );
    ImplIdentity {
        interface_args: interface.generics.iter().map(canonical_closed_ty).collect(),
        interface: interface.name,
        for_ty_pattern: canonical_closed_ty(&header.for_ty_pattern.to_plain()),
        bounds: header
            .generic_params
            .iter()
            .map(|(_, bounds)| {
                let mut bounds: Vec<ClosedInterface> = bounds
                    .iter()
                    .map(|bound| {
                        ClosedInterface::from_constraint(&bound.to_plain().map_tys(canonical_plain))
                    })
                    .collect();
                bounds.sort();
                bounds
            })
            .collect(),
    }
}

/// A frame parameter spelled by its slot alone (`#N`, the display
/// convention for frame indices), so identity never sees the written name.
fn canonical_param(index: u32) -> ParamTy {
    ParamTy::new(index, Name::new(format!("#{index}")))
}

fn canonical_plain(ty: &baml_type::Ty) -> baml_type::Ty {
    baml_type::unify::rewrite_ty(ty, &mut |ty| match ty {
        baml_type::Ty::TypeVar(param) => {
            Some(baml_type::Ty::TypeVar(canonical_param(param.index())))
        }
        _ => None,
    })
}

fn canonical_closed_ty(ty: &baml_type::Ty) -> ClosedTy {
    ClosedTy::from_plain(&canonical_plain(ty))
}

// ── Locs ─────────────────────────────────────────────────────────────────────

/// An implementation block a package exports, by identity — never by row
/// index: a row's position in the interface is a serialization accident,
/// while [`ImplIdentity`] is what coherence guarantees unique per package.
#[salsa::interned(debug)]
pub struct ExternImplLoc<'db> {
    #[returns(clone)]
    pub package: SourceRoot,
    #[returns(ref)]
    pub identity: ImplIdentity,
}

/// WHERE an exported function row lives. Built ONLY by the mint fns below,
/// from the key the row was found under — never from the row's own
/// `target`, which is blob-controlled data.
///
/// Lifetime-free on purpose: salsa stores interned fields as `'static`, so
/// an impl-provided row carries its block's KEY inline rather
/// than the block's interned handle ([`ExternFunctionLoc::impl_block`]
/// re-interns it, a hash lookup).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExternRowAddr {
    /// A row the package DECLARES: `Free { function }` addresses
    /// `functions[namespace][name]`, `Method { class, name }` a row of that
    /// class's `methods`, `Interface { interface, method }` a row of that
    /// interface's `required_methods ++ default_methods`. Each family holds
    /// at most one row per target, so the target is injective here — and
    /// NEVER reaches into `impls`, whose rows share the `Interface { I, m }`
    /// slot with the interface's own row.
    Declared(ExternalCallTarget),
    /// A row an `ExportedImpl` PROVIDES: its `target` is the interface's
    /// dispatch slot (shared with every other implementor), so it is
    /// addressed by its block's key instead.
    ImplProvided {
        package: SourceRoot,
        identity: ImplIdentity,
        method: Name,
    },
    /// A row an interface's `default implements<T> I for T` PROVIDES (BEP-104):
    /// addressed by its owning interface's head and method name.
    DefaultImplProvided { interface: DeclName, method: Name },
}

/// The identity of an exported function row.
#[salsa::interned(debug)]
pub struct ExternFunctionLoc<'db> {
    #[returns(ref)]
    pub addr: ExternRowAddr,
}

impl<'db> ExternFunctionLoc<'db> {
    /// The package the row lives in, from the ADDRESS — never from the
    /// row's own `target`, whose heads a blob spells for itself.
    pub fn package(self, db: &'db dyn baml_compiler2_hir::Db) -> SourceRoot {
        match self.addr(db) {
            ExternRowAddr::Declared(target) => target_head(target).root(),
            ExternRowAddr::ImplProvided { package, .. } => *package,
            ExternRowAddr::DefaultImplProvided { interface, .. } => interface.root(),
        }
    }

    /// The dispatch slot this row occupies, from the ADDRESS: a declared
    /// row's own target; the implemented interface's `{ I, m }` slot for an
    /// impl-provided row. Equal to the row's `target` for every honest row
    /// (the substrate's oracles pin it), and the HONEST answer when a blob's
    /// `target` lies — which is why consumers link and trust through this,
    /// never through `extern_function_row(..).target`.
    pub fn slot(self, db: &'db dyn baml_compiler2_hir::Db) -> ExternalCallTarget {
        match self.addr(db) {
            ExternRowAddr::Declared(target) => target.clone(),
            ExternRowAddr::ImplProvided {
                identity: ImplIdentity { interface, .. },
                method,
                ..
            }
            | ExternRowAddr::DefaultImplProvided { interface, method } => {
                ExternalCallTarget::Interface {
                    interface: interface.clone(),
                    method: method.clone(),
                }
            }
        }
    }

    /// The impl block that provides this row, for an impl-provided row.
    /// `None` IS the answer for a declared row.
    pub fn impl_block(self, db: &'db dyn baml_compiler2_hir::Db) -> Option<ExternImplLoc<'db>> {
        match self.addr(db) {
            ExternRowAddr::Declared(_) | ExternRowAddr::DefaultImplProvided { .. } => None,
            ExternRowAddr::ImplProvided {
                package, identity, ..
            } => Some(ExternImplLoc::new(db, *package, identity.clone())),
        }
    }
}

// ── Row reads ────────────────────────────────────────────────────────────────

fn type_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<&'db ExportedType> {
    package_interface(db, qtn.root()).lookup_type(qtn.namespace(), qtn.name())
}

/// The `default implements<T> I for T` block of the interface at `interface`.
fn default_impl_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
) -> Option<&'db ExportedImpl> {
    match type_row_at(db, interface)? {
        ExportedType::Interface { default_impl, .. } => default_impl.as_deref(),
        _ => None,
    }
}

/// The row at `addr`, if the package exports one: the ONE name-keyed row
/// read. `Option` is legitimate here and in the mint fns only — absence
/// means "no such member"; every read through a minted loc is total.
fn extern_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    addr: &ExternRowAddr,
) -> Option<&'db ExportedFunction> {
    let named = |methods: &'db [ExportedFunction], name: &Name| {
        methods.iter().find(|method| method.name == *name)
    };
    match addr {
        ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => {
            package_interface(db, function.root())
                .lookup_function(function.namespace(), function.name())
        }
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, name }) => {
            match type_row_at(db, class)? {
                ExportedType::Class { methods, .. } => named(methods, name),
                _ => None,
            }
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, method }) => {
            match type_row_at(db, interface)? {
                ExportedType::Interface {
                    required_methods,
                    default_methods,
                    ..
                } => named(required_methods, method).or_else(|| named(default_methods, method)),
                _ => None,
            }
        }
        ExternRowAddr::ImplProvided {
            package,
            identity,
            method,
        } => named(&impl_row_at(db, *package, identity)?.methods, method),
        ExternRowAddr::DefaultImplProvided { interface, method } => {
            named(&default_impl_at(db, interface)?.methods, method)
        }
    }
}

/// The row `function` names. TOTAL: the loc was minted from a row in the
/// current revision's interface input, so a miss is a compiler bug.
pub fn extern_function_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> &'db ExportedFunction {
    let addr = function.addr(db);
    extern_row_at(db, addr).unwrap_or_else(|| no_row("function", addr))
}

/// `` `implement I for T` `` — an impl identity by its heads, for messages.
pub(crate) fn spell_impl_identity(identity: &ImplIdentity, viewpoint: &Viewpoint) -> String {
    format!(
        "`implement {} for {}`",
        identity.interface.spell(viewpoint),
        identity.for_ty_pattern.to_plain().spell(viewpoint),
    )
}

/// Every impl row the package exports, by identity.
///
/// Two rows with one identity overlap trivially, and coherence rejects that
/// at the source compile, so a faithful export never carries it;
/// [`crate::package_interface::import_interface`] refuses a blob that does
/// (`ImportError::DuplicateImpl`) before it can be mounted. Every package
/// this index is built for is a mounted one, so the collision is an
/// invariant here, not an outcome.
#[salsa::tracked(returns(ref))]
fn package_impl_index(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
) -> FxHashMap<ImplIdentity, usize> {
    let mut index = FxHashMap::default();
    for (row, exported) in package_interface(db, package).impls.iter().enumerate() {
        let earlier = index.insert(exported_impl_identity(exported), row);
        assert!(
            earlier.is_none(),
            "package `{}` was mounted with two impl rows of one identity (rows {earlier:?} and \
             {row}), which `import_interface` refuses",
            Viewpoint::canonical(db).display_package(package),
        );
    }
    index
}

fn impl_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> Option<&'db ExportedImpl> {
    let row = *package_impl_index(db, package).get(identity)?;
    Some(&package_interface(db, package).impls[row])
}

/// The row `block` names. TOTAL, as [`extern_function_row`].
pub fn extern_impl_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
) -> &'db ExportedImpl {
    let identity = block.identity(db);
    impl_row_at(db, block.package(db), identity).unwrap_or_else(|| no_row("impl", identity))
}

/// The matching facts of an exported impl row, in the location-free shape
/// the impl registry matches: one road for runtime mounts and the
/// precompiled stdlib alike (the interface is a salsa input on the root, so
/// replacing a mount invalidates this like any other memo).
#[salsa::tracked(returns(ref))]
pub fn extern_impl_facts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
) -> ImplHeader {
    crate::impls::exported_impl_facts(extern_impl_row(db, block))
}

/// The row's signature in the shape the source twin
/// ([`crate::callable::function_signature_ty`]) has — a projection of the
/// row, whose parameter modes the export already mapped from `has_default`.
#[salsa::tracked(returns(ref))]
pub fn extern_signature_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> FunctionSignatureTy {
    let row = extern_function_row(db, function);
    FunctionSignatureTy {
        params: row.params.clone(),
        return_type: row.return_type.clone(),
        generic_params: row.generic_params.clone(),
        builtin_kind: row.builtin_kind,
    }
}

// ── Owner frame ──────────────────────────────────────────────────────────────
//
// Every field of a row is read off [`extern_function_row`] directly — there
// are deliberately no per-field accessors, so a consumer holds ONE total read
// rather than several queries that could drift. The one derived read follows.

/// The generic frame the row's owner contributes ahead of the row's own
/// parameters, with each slot's declared bounds: the CLASS row's frame for
/// a class method, borrowed from the row; `[Self] ++ the interface's
/// generics` for an interface method, `Self` bounded by the interface at its
/// own parameters — the source frame (`lower::interface_scope_bounds`),
/// which an exported row's own generics index into, built here since no
/// row holds it whole; the impl's own frame for a provided method; EMPTY for
/// a free function.
pub fn extern_owner_generics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> (Cow<'db, [ParamTy]>, Cow<'db, [Vec<baml_type::Interface>]>) {
    match function.addr(db) {
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => {
            let row = class_row_at(db, class);
            (
                Cow::Borrowed(row.generic_params),
                Cow::Borrowed(row.generic_param_bounds),
            )
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
            let row = interface_row_at(db, interface);
            let args = row
                .generic_params
                .iter()
                .map(|param| baml_type::Ty::TypeVar(param.clone()))
                .collect();
            // `Self`'s self-bound carries no pins, as in source: a
            // `Self.Member` projection reduces through the resolver.
            let self_bound = baml_type::Interface::new(interface.clone(), args, Box::new([]));
            let mut params = vec![row.self_param.clone()];
            params.extend_from_slice(row.generic_params);
            let mut bounds = vec![vec![self_bound]];
            bounds.extend_from_slice(row.param_bounds);
            (Cow::Owned(params), Cow::Owned(bounds))
        }
        // A provided method's owner frame is its impl's generics, the
        // identity's canonical frame, as for a source impl's body.
        ExternRowAddr::ImplProvided { identity, .. } => (
            Cow::Owned(identity.frame()),
            Cow::Owned(
                identity
                    .bounds
                    .iter()
                    .map(|bounds| bounds.iter().map(ClosedInterface::to_plain).collect())
                    .collect(),
            ),
        ),
        ExternRowAddr::DefaultImplProvided { interface, .. } => {
            let block =
                default_impl_at(db, interface).unwrap_or_else(|| no_row("default impl", interface));
            (
                Cow::Borrowed(block.generic_params.as_slice()),
                Cow::Borrowed(block.param_bounds.as_slice()),
            )
        }
        ExternRowAddr::Declared(ExternalCallTarget::Free { .. }) => {
            (Cow::Borrowed(&[]), Cow::Borrowed(&[]))
        }
    }
}

// ── Mint boundary: the ONLY constructors ─────────────────────────────────────
//
// Each mints from the key the row was found under, never from the row's
// `target` (blob-controlled data: a forged target must not be able to make
// a consumer link to another package's symbol). `Option` here means "no
// such member" and nowhere else.

fn mint(db: &dyn baml_compiler2_hir::Db, addr: ExternRowAddr) -> Option<ExternFunctionLoc<'_>> {
    extern_row_at(db, &addr)?;
    Some(ExternFunctionLoc::new(db, addr))
}

// ── The ladder's lane gate ───────────────────────────────────────────────────
//
// A package's rows are minted for CONSUMERS only when the package is served
// from its interface; a source-backed package's declarations are its items,
// and its rows exist only for export. The `mounted_*` mints apply that gate,
// so a resolution ladder that consults them cannot answer a source item with
// an extern loc. The `extern_*` mints are for callers that hold a
// served-root head already.

/// [`extern_function_named`] for a package served from its interface.
pub fn mounted_function_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    is_served_from_interface(db, root).then(|| extern_function_named(db, root, namespace, name))?
}

/// [`extern_class_method`] for a class of a package served from its interface.
pub fn mounted_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    is_served_from_interface(db, class.root()).then(|| extern_class_method(db, class, name))?
}

/// [`extern_interface_method`] for an interface of a package served from its
/// interface.
pub fn mounted_interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    is_served_from_interface(db, interface.root())
        .then(|| extern_interface_method(db, interface, name))?
}

/// The free function `namespace.name` of `root`, if exported — by the
/// identity of its defining row, which a re-export names in another package.
pub fn extern_function_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let function = exported_function_head(db, root, namespace, name)?;
    mint(
        db,
        ExternRowAddr::Declared(ExternalCallTarget::Free { function }),
    )
}

/// The inherent method `name` of the exported class `class`, if any.
pub fn extern_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint(
        db,
        ExternRowAddr::Declared(ExternalCallTarget::Method {
            class: class.clone(),
            name: name.clone(),
        }),
    )
}

/// The required or default method `method` the exported interface
/// `interface` DECLARES, if any — never a row an implementor provides.
pub fn extern_interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint(
        db,
        ExternRowAddr::Declared(ExternalCallTarget::Interface {
            interface: interface.clone(),
            method: method.clone(),
        }),
    )
}

/// The default body served interface `interface` gives its method `method`,
/// if it declares one with a body.
pub fn extern_interface_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let ExportedType::Interface {
        default_methods, ..
    } = type_row_at(db, interface)?
    else {
        return None;
    };
    default_methods
        .iter()
        .any(|row| row.name == *method)
        .then(|| extern_interface_method(db, interface, method))?
}

/// The method `method` the exported impl `block` provides, if any.
pub fn extern_impl_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint(
        db,
        ExternRowAddr::ImplProvided {
            package: block.package(db),
            identity: block.identity(db).clone(),
            method: method.clone(),
        },
    )
}

/// The method `method` the exported `default implements<T> I for T` provides, if any.
pub fn extern_default_impl_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint(
        db,
        ExternRowAddr::DefaultImplProvided {
            interface: interface.clone(),
            method: method.clone(),
        },
    )
}

/// The impl row of `package` with `identity`, if it exports one.
pub fn extern_impl_block(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: ImplIdentity,
) -> Option<ExternImplLoc<'_>> {
    package_impl_index(db, package)
        .contains_key(&identity)
        .then(|| ExternImplLoc::new(db, package, identity))
}
