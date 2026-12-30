//! The External lane of [`DeclRef`]: identity for declarations a package
//! exports WITHOUT source.
//!
//! A package served from its compiler interface (a runtime mount, the
//! precompiled stdlib in a runtime compile, later a cached dependency) has
//! ROWS, not items: the `ExportedFunction` / `ExportedImpl` rows of its
//! [`PackageInterface`](crate::package_interface::PackageInterface). Before
//! this module a mounted callable had no identity — consumers carried a name
//! bundle ([`ExternalCallTarget`]) plus a copied descriptor, and every
//! consultation re-resolved the bundle by name with an `Option`. Here a row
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
//! lane as a runtime mount. Nothing here consults `is_served_from_interface`
//! either — that gate belongs to the resolution LADDER that decides which
//! lane to ask first; the `mounted_*` twins below apply it for ladders that
//! must never answer a source item with an extern loc.

use std::borrow::Cow;

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    contributions::Definition,
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, TypeAliasLoc},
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
        ExportedImpl, ExportedType, package_interface,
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
/// row — the External twin of [`Definition`]. A `let` has no row
/// (`ExportedLet` is out of scope), so none is representable here.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternDefinition<'db> {
    Class(ExternClassLoc<'db>),
    Enum(ExternEnumLoc<'db>),
    Interface(ExternInterfaceLoc<'db>),
    TypeAlias(ExternTypeAliasLoc<'db>),
    Function(ExternFunctionLoc<'db>),
}

impl std::fmt::Debug for ExternDefinition<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Class(_) => f.write_str("ExternDefinition::Class(..)"),
            Self::Enum(_) => f.write_str("ExternDefinition::Enum(..)"),
            Self::Interface(_) => f.write_str("ExternDefinition::Interface(..)"),
            Self::TypeAlias(_) => f.write_str("ExternDefinition::TypeAlias(..)"),
            Self::Function(_) => f.write_str("ExternDefinition::Function(..)"),
        }
    }
}

impl<'db> ExternDefinition<'db> {
    /// The declaration's item name.
    pub fn name(self, db: &'db dyn baml_compiler2_hir::Db) -> Name {
        match self {
            Self::Class(loc) => loc.head(db).name().clone(),
            Self::Enum(loc) => loc.head(db).name().clone(),
            Self::Interface(loc) => loc.head(db).name().clone(),
            Self::TypeAlias(loc) => loc.head(db).name().clone(),
            Self::Function(loc) => extern_function_row(db, loc).name.clone(),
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
            Self::Function(loc) => match &extern_function_row(db, loc).target {
                ExternalCallTarget::Free { function } => function.clone(),
                ExternalCallTarget::Method { class, .. } => class.clone(),
                ExternalCallTarget::Interface { interface, .. } => interface.clone(),
            },
        }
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
    if !served(db, root) {
        return None;
    }
    let head = crate::package_interface::defining_head(
        db,
        DeclName::in_root(root, namespace.to_vec(), name.clone()),
    );
    extern_class_loc(db, &head)
        .map(ExternDefinition::Class)
        .or_else(|| extern_enum_loc(db, &head).map(ExternDefinition::Enum))
        .or_else(|| extern_interface_loc(db, &head).map(ExternDefinition::Interface))
        .or_else(|| extern_alias_loc(db, &head).map(ExternDefinition::TypeAlias))
        .or_else(|| {
            extern_function_named(db, root, namespace, name).map(ExternDefinition::Function)
        })
}

// ── Type rows ────────────────────────────────────────────────────────────────
//
// A type row is addressed by its head — the one lane-uniform identity types
// already have — but as an INTERNED loc minted only from a row that exists,
// so that a `DeclName` fabricated anywhere (`DeclName::in_root(..)`) cannot
// pose as a declaration. One total read per kind hands the whole row back.

/// The identity of an exported class row.
#[salsa::interned]
pub struct ExternClassLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported enum row.
#[salsa::interned]
pub struct ExternEnumLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported interface row.
#[salsa::interned]
pub struct ExternInterfaceLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported type-alias row.
#[salsa::interned]
pub struct ExternTypeAliasLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

/// The identity of an exported top-level binding row: a global variable or a
/// client of a package served from its interface.
#[salsa::interned]
pub struct ExternLetLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

impl std::fmt::Debug for ExternLetLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternLetLoc(..)")
    }
}

/// The top-level binding `namespace.name` of a package served from its
/// interface, if the package exports one there.
pub fn mounted_let_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternLetLoc<'db>> {
    if !served(db, root) {
        return None;
    }
    package_interface(db, root).lookup_value(namespace, name)?;
    Some(ExternLetLoc::new(
        db,
        DeclName::in_root(root, namespace.to_vec(), name.clone()),
    ))
}

/// The exported row an [`ExternLetLoc`] was minted from.
pub fn extern_let_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: ExternLetLoc<'db>,
) -> &'db crate::package_interface::ExportedValue {
    let head = binding.head(db);
    package_interface(db, head.root())
        .lookup_value(head.namespace(), head.name())
        .unwrap_or_else(|| {
            panic!(
                "internal error: no exported value row for `{}`; an `ExternLetLoc` is minted \
                 only from a row in the current revision's package interface",
                head.name()
            )
        })
}

impl std::fmt::Debug for ExternClassLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternClassLoc(..)")
    }
}

impl std::fmt::Debug for ExternEnumLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternEnumLoc(..)")
    }
}

impl std::fmt::Debug for ExternInterfaceLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternInterfaceLoc(..)")
    }
}

impl std::fmt::Debug for ExternTypeAliasLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternTypeAliasLoc(..)")
    }
}

/// An exported class row, borrowed whole from the package interface. A row
/// is data only: its identity is the loc it was read through, never a field
/// the blob controls.
#[derive(Clone, Copy)]
pub struct ClassRow<'db> {
    pub body: ClassRowBody<'db>,
    pub methods: &'db [ExportedFunction],
    pub generic_params: &'db [ParamTy],
    pub generic_param_bounds: &'db [Vec<baml_type::Interface>],
    pub is_panic: bool,
}

/// What an extern class holds: its fields, or the `rust class` kind of the
/// Rust-owned state in their place.
#[derive(Clone, Copy)]
pub enum ClassRowBody<'db> {
    Fields(&'db [(Name, baml_type::Ty, ExportedFieldAttrs)]),
    RustType(baml_base::RustPayloadKind),
}

impl<'db> ClassRowBody<'db> {
    /// The fields, of which a `rust class` has none.
    pub fn fields(self) -> &'db [(Name, baml_type::Ty, ExportedFieldAttrs)] {
        match self {
            Self::Fields(fields) => fields,
            Self::RustType(_) => &[],
        }
    }
}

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

fn no_type_row(db: &dyn baml_compiler2_hir::Db, kind: &str, head: &DeclName) -> ! {
    panic!(
        "internal error: no exported {kind} row for `{}`; an extern type loc is minted only from \
         a row in the current revision's package interface",
        head.spell(&Viewpoint::canonical(db))
    )
}

/// The row `class` names. TOTAL, as [`extern_function_row`].
pub fn extern_class_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ExternClassLoc<'db>,
) -> ClassRow<'db> {
    let head = class.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::Class {
            qtn: _,
            body,
            methods,
            generic_params,
            generic_param_bounds,
            is_panic,
            ..
        }) => ClassRow {
            body: match body {
                ExportedClassBody::Fields(fields) => ClassRowBody::Fields(fields),
                ExportedClassBody::RustType(kind) => ClassRowBody::RustType(*kind),
            },
            methods,
            generic_params,
            generic_param_bounds,
            is_panic: *is_panic,
        },
        Some(
            ExportedType::Enum { .. }
            | ExportedType::Interface { .. }
            | ExportedType::TypeAlias { .. },
        )
        | None => no_type_row(db, "class", head),
    }
}

/// The row `enum_loc` names. TOTAL, as [`extern_function_row`].
pub fn extern_enum_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: ExternEnumLoc<'db>,
) -> EnumRow<'db> {
    let head = enum_loc.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::Enum {
            qtn: _, variants, ..
        }) => EnumRow { variants },
        Some(
            ExportedType::Class { .. }
            | ExportedType::Interface { .. }
            | ExportedType::TypeAlias { .. },
        )
        | None => no_type_row(db, "enum", head),
    }
}

/// The row `interface` names. TOTAL, as [`extern_function_row`].
pub fn extern_interface_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: ExternInterfaceLoc<'db>,
) -> InterfaceRow<'db> {
    let head = interface.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::Interface {
            qtn: _,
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
        }) => InterfaceRow {
            self_param,
            generic_params,
            param_bounds,
            requires,
            associated_types,
            fields,
            required_methods,
            default_methods,
            in_class_only: *in_class_only,
        },
        Some(
            ExportedType::Class { .. } | ExportedType::Enum { .. } | ExportedType::TypeAlias { .. },
        )
        | None => no_type_row(db, "interface", head),
    }
}

/// The value the alias row `alias` names — already resolved by the
/// exporter (one level, as `crate::lower::type_alias_value` resolves a
/// source alias). TOTAL, as [`extern_function_row`].
pub fn extern_alias_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: ExternTypeAliasLoc<'db>,
) -> &'db baml_type::Ty {
    let head = alias.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::TypeAlias { resolved, .. }) => resolved,
        Some(
            ExportedType::Class { .. } | ExportedType::Enum { .. } | ExportedType::Interface { .. },
        )
        | None => no_type_row(db, "type alias", head),
    }
}

/// The generic parameters declared on a mounted type alias row.
pub fn extern_alias_generic_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: ExternTypeAliasLoc<'db>,
) -> &'db [ParamTy] {
    let head = alias.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::TypeAlias { generic_params, .. }) => generic_params,
        Some(
            ExportedType::Class { .. } | ExportedType::Enum { .. } | ExportedType::Interface { .. },
        )
        | None => no_type_row(db, "type alias", head),
    }
}

/// The class `head` names, if its package exports one.
pub(crate) fn extern_class_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternClassLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::Class { .. })
        .then(|| ExternClassLoc::new(db, head.clone()))
}

/// The enum `head` names, if its package exports one.
pub(crate) fn extern_enum_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternEnumLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::Enum { .. })
        .then(|| ExternEnumLoc::new(db, head.clone()))
}

/// The interface `head` names, if its package exports one.
pub(crate) fn extern_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternInterfaceLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::Interface { .. })
        .then(|| ExternInterfaceLoc::new(db, head.clone()))
}

/// The type alias `head` names, if its package exports one.
pub(crate) fn extern_alias_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternTypeAliasLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::TypeAlias { .. })
        .then(|| ExternTypeAliasLoc::new(db, head.clone()))
}

/// `extern_class_loc` for a package served from its interface.
pub fn mounted_class_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternClassLoc<'db>> {
    served(db, head.root()).then(|| extern_class_loc(db, head))?
}

/// `extern_enum_loc` for a package served from its interface.
pub fn mounted_enum_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternEnumLoc<'db>> {
    served(db, head.root()).then(|| extern_enum_loc(db, head))?
}

/// `extern_interface_loc` for a package served from its interface.
pub fn mounted_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternInterfaceLoc<'db>> {
    served(db, head.root()).then(|| extern_interface_loc(db, head))?
}

/// `extern_alias_loc` for a package served from its interface.
pub fn mounted_alias_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternTypeAliasLoc<'db>> {
    served(db, head.root()).then(|| extern_alias_loc(db, head))?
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
        // An impl frame's parameters are its declared generics, numbered
        // `0..n` (`ParamTy::extend_frame`); every type variable the identity
        // carries is one of them.
        if cfg!(debug_assertions) {
            let arity = self.bounds.len();
            let check = |ty: &baml_type::Ty| {
                baml_type::unify::rewrite_ty(ty, &mut |ty| {
                    if let baml_type::Ty::TypeVar(param) = ty {
                        debug_assert!(
                            (param.index() as usize) < arity,
                            "impl frame parameter {param} has index {} outside 0..{arity}",
                            param.index()
                        );
                    }
                    None
                });
            };
            check(&self.for_ty_pattern.to_plain());
            for ty in &self.interface_args {
                check(&ty.to_plain());
            }
            for bound in self.bounds.iter().flatten() {
                check(&bound.to_plain().to_ty());
            }
        }
        (0..self.bounds.len())
            .map(|index| canonical_param(u32::try_from(index).expect("impl frames fit u32")))
            .collect()
    }
}

/// The identity of an exported impl row: the same canonicalization as
/// [`impl_identity`], over the row's facts.
pub fn exported_impl_identity(row: &ExportedImpl) -> ImplIdentity {
    impl_identity(&crate::impls::exported_impl_facts(row))
}

/// The identity of a resolved impl header, from whichever lane it came.
pub fn impl_identity(
    ImplHeader {
        interface,
        for_ty_pattern,
        generic_params,
    }: &ImplHeader,
) -> ImplIdentity {
    debug_assert!(
        interface.associated_types.is_empty(),
        "an impl header carries no associated-type pins (E0001), so the identity drops none"
    );
    ImplIdentity {
        interface: interface.name.clone(),
        interface_args: interface
            .generics
            .iter()
            .map(|arg| {
                let arg = ClosedTy::try_from(arg).unwrap_or_else(|_| {
                    unreachable!("ClosedInterface invariant: every carried type is closed")
                });
                canonical_closed_ty(&arg)
            })
            .collect(),
        for_ty_pattern: canonical_closed_ty(for_ty_pattern),
        bounds: generic_params
            .iter()
            .map(|(_, bounds)| {
                let mut bounds: Vec<ClosedInterface> =
                    bounds.iter().map(canonical_closed_interface).collect();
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

fn canonical_closed_ty(ty: &ClosedTy) -> ClosedTy {
    ClosedTy::from_plain(&canonical_plain(&ty.to_plain()))
}

fn canonical_closed_interface(interface: &ClosedInterface) -> ClosedInterface {
    ClosedInterface::from_constraint(&interface.to_plain().map_tys(canonical_plain))
}

// ── Locs ─────────────────────────────────────────────────────────────────────

/// An implementation block a package exports, by identity — never by row
/// index: a row's position in the interface is a serialization accident,
/// while [`ImplIdentity`] is what coherence guarantees unique per package.
#[salsa::interned]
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
/// Lifetime-free on purpose: salsa 0.26 stores interned fields as
/// `'static`, so an impl-provided row carries its block's KEY inline rather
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
#[salsa::interned]
pub struct ExternFunctionLoc<'db> {
    #[returns(ref)]
    pub addr: ExternRowAddr,
}

impl<'db> ExternFunctionLoc<'db> {
    /// The package the row lives in, from the ADDRESS — never from the
    /// row's own `target`, whose heads a blob spells for itself.
    pub fn package(self, db: &'db dyn baml_compiler2_hir::Db) -> SourceRoot {
        match self.addr(db) {
            ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => function.root(),
            ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => class.root(),
            ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
                interface.root()
            }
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
                identity, method, ..
            } => ExternalCallTarget::Interface {
                interface: identity.interface.clone(),
                method: method.clone(),
            },
            ExternRowAddr::DefaultImplProvided { interface, method } => {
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
            } => Some(
                extern_impl_block(db, *package, identity.clone()).unwrap_or_else(|| {
                    panic!(
                        "internal error: no exported impl row for {}; an impl-provided \
                         `ExternFunctionLoc` is minted only from a block in the current \
                         revision's package interface",
                        spell_impl(db, *package, identity)
                    )
                }),
            ),
        }
    }
}

// Salsa interned types don't auto-derive Debug — the `hir::loc` convention.
impl std::fmt::Debug for ExternImplLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternImplLoc(..)")
    }
}

impl std::fmt::Debug for ExternFunctionLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternFunctionLoc(..)")
    }
}

// ── Row reads ────────────────────────────────────────────────────────────────

fn type_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<&'db ExportedType> {
    package_interface(db, qtn.root()).lookup_type(qtn.namespace(), qtn.name())
}

/// The row at `addr`, if the package exports one: the ONE name-keyed row
/// read. `Option` is legitimate here and in the mint fns only — absence
/// means "no such member"; every read through a minted loc is total.
fn extern_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    addr: &ExternRowAddr,
) -> Option<&'db ExportedFunction> {
    match addr {
        ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => {
            package_interface(db, function.root())
                .lookup_function(function.namespace(), function.name())
        }
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, name }) => {
            let ExportedType::Class { methods, .. } = type_row_at(db, class)? else {
                return None;
            };
            methods.iter().find(|method| method.name == *name)
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, method }) => {
            let ExportedType::Interface {
                required_methods,
                default_methods,
                ..
            } = type_row_at(db, interface)?
            else {
                return None;
            };
            required_methods
                .iter()
                .chain(default_methods)
                .find(|row| row.name == *method)
        }
        ExternRowAddr::ImplProvided {
            package,
            identity,
            method,
        } => impl_row_at(db, *package, identity)?
            .methods
            .iter()
            .find(|row| row.name == *method),
        ExternRowAddr::DefaultImplProvided { interface, method } => {
            let ExportedType::Interface {
                default_impl: Some(default_impl),
                ..
            } = type_row_at(db, interface)?
            else {
                return None;
            };
            default_impl.methods.iter().find(|row| row.name == *method)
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
    extern_row_at(db, addr).unwrap_or_else(|| {
        panic!(
            "internal error: no exported function row for {}; an `ExternFunctionLoc` is minted \
             only from a row in the current revision's package interface",
            spell_addr(db, addr)
        )
    })
}

fn spell_addr(db: &dyn baml_compiler2_hir::Db, addr: &ExternRowAddr) -> String {
    let viewpoint = Viewpoint::canonical(db);
    match addr {
        ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => {
            format!("function `{}`", function.spell(&viewpoint))
        }
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, name }) => {
            format!("method `{}.{name}`", class.spell(&viewpoint))
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, method }) => {
            format!(
                "interface method `{}.{method}`",
                interface.spell(&viewpoint)
            )
        }
        ExternRowAddr::ImplProvided {
            package,
            identity,
            method,
        } => format!(
            "method `{method}` of {}",
            spell_impl(db, *package, identity)
        ),
        ExternRowAddr::DefaultImplProvided { interface, method } => format!(
            "default impl method `{}.{method}`",
            interface.spell(&viewpoint)
        ),
    }
}

fn spell_impl(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> String {
    let viewpoint = Viewpoint::canonical(db);
    format!(
        "{} in package `{}`",
        spell_impl_identity(identity, &viewpoint),
        viewpoint.display_package(package),
    )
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
) -> FxHashMap<ImplIdentity, u32> {
    let mut index = FxHashMap::default();
    for (row, exported) in package_interface(db, package).impls.iter().enumerate() {
        let row = u32::try_from(row).expect("impl row count fits in u32");
        let identity = exported_impl_identity(exported);
        if let Some(earlier) = index.insert(identity.clone(), row) {
            let viewpoint = Viewpoint::canonical(db);
            unreachable!(
                "package `{}` was mounted with two impl rows of one identity ({}; rows {earlier} \
                 and {row}), which `import_interface` refuses",
                viewpoint.display_package(package),
                spell_impl_identity(&identity, &viewpoint),
            );
        }
    }
    index
}

fn impl_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> Option<&'db ExportedImpl> {
    let row = *package_impl_index(db, package).get(identity)?;
    Some(&package_interface(db, package).impls[usize::try_from(row).expect("u32 fits in usize")])
}

/// The row `block` names. TOTAL, as [`extern_function_row`].
pub fn extern_impl_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
) -> &'db ExportedImpl {
    let package = block.package(db);
    let identity = block.identity(db);
    impl_row_at(db, package, identity).unwrap_or_else(|| {
        panic!(
            "internal error: no exported impl row for {}; an `ExternImplLoc` is minted only from \
             a row in the current revision's package interface",
            spell_impl(db, package, identity)
        )
    })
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

/// The associated types an exported impl row provides.
#[salsa::tracked(returns(ref))]
pub(crate) fn extern_impl_associated_types<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
) -> Vec<(Name, ClosedTy)> {
    extern_impl_row(db, block)
        .associated_types
        .iter()
        .map(|(name, ty)| (name.clone(), ClosedTy::from_plain(ty)))
        .collect()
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
/// row holds it whole; EMPTY for a free function and for an impl-provided
/// row, whose frame is the matched impl's, realized by the caller.
pub fn extern_owner_generics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> (Cow<'db, [ParamTy]>, Cow<'db, [Vec<baml_type::Interface>]>) {
    match function.addr(db) {
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => {
            match type_row_at(db, class) {
                Some(ExportedType::Class {
                    generic_params,
                    generic_param_bounds,
                    ..
                }) => (
                    Cow::Borrowed(generic_params.as_slice()),
                    Cow::Borrowed(generic_param_bounds.as_slice()),
                ),
                Some(
                    ExportedType::Enum { .. }
                    | ExportedType::Interface { .. }
                    | ExportedType::TypeAlias { .. },
                )
                | None => panic!(
                    "internal error: the class row of {} is gone from the interface that minted \
                     the method row",
                    spell_addr(db, function.addr(db))
                ),
            }
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
            match type_row_at(db, interface) {
                Some(ExportedType::Interface {
                    self_param,
                    generic_params,
                    param_bounds,
                    ..
                }) => {
                    let args: Box<[baml_type::Ty]> = generic_params
                        .iter()
                        .map(|param| baml_type::Ty::TypeVar(param.clone()))
                        .collect();
                    let mut params = Vec::with_capacity(1 + generic_params.len());
                    params.push(self_param.clone());
                    params.extend(generic_params.iter().cloned());
                    let mut bounds = Vec::with_capacity(params.len());
                    // `Self`'s self-bound carries no pins, as in source: a
                    // `Self.Member` projection reduces through the resolver.
                    bounds.push(vec![baml_type::Interface::new(
                        interface.clone(),
                        args,
                        Box::new([]),
                    )]);
                    bounds.extend(param_bounds.iter().cloned());
                    (Cow::Owned(params), Cow::Owned(bounds))
                }
                Some(
                    ExportedType::Class { .. }
                    | ExportedType::Enum { .. }
                    | ExportedType::TypeAlias { .. },
                )
                | None => panic!(
                    "internal error: the interface row of {} is gone from the interface that \
                     minted the method row",
                    spell_addr(db, function.addr(db))
                ),
            }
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
        ExternRowAddr::DefaultImplProvided { interface, .. } => match type_row_at(db, interface) {
            Some(ExportedType::Interface {
                default_impl: Some(default_impl),
                ..
            }) => (
                Cow::Borrowed(default_impl.generic_params.as_slice()),
                Cow::Borrowed(default_impl.param_bounds.as_slice()),
            ),
            _ => panic!(
                "internal error: the default_impl row of {} is gone from the interface that \
                     minted the method row",
                spell_addr(db, function.addr(db))
            ),
        },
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

fn mint_declared(
    db: &dyn baml_compiler2_hir::Db,
    target: ExternalCallTarget,
) -> Option<ExternFunctionLoc<'_>> {
    let addr = ExternRowAddr::Declared(target);
    extern_row_at(db, &addr)?;
    Some(ExternFunctionLoc::new(db, addr))
}

// ── The ladder's lane gate ───────────────────────────────────────────────────
//
// A package's rows are minted for CONSUMERS only when the package is served
// from its interface; a source-backed package's declarations are its items,
// and its rows exist only for export. The `mounted_*` twins of the three
// declared mints apply that gate (the same one `mounted_type_row` applies to
// type rows), so a resolution ladder that consults them cannot answer a
// source item with an extern loc. The ungated mints below are for callers
// that hold a served-root head already — every caller today sits behind a
// served gate of its own.

fn served(db: &dyn baml_compiler2_hir::Db, root: SourceRoot) -> bool {
    baml_compiler2_hir::package::is_served_from_interface(db, root)
}

/// [`extern_function_named`] for a package served from its interface.
pub fn mounted_function_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    served(db, root).then(|| extern_function_named(db, root, namespace, name))?
}

/// [`extern_class_method`] for a class of a package served from its interface.
pub fn mounted_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    served(db, class.root()).then(|| extern_class_method(db, class, name))?
}

/// [`extern_interface_method`] for an interface of a package served from its
/// interface.
pub fn mounted_interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    served(db, interface.root()).then(|| extern_interface_method(db, interface, name))?
}

/// The free function `namespace.name` of `root`, if exported — by the
/// identity of its defining row, which a re-export names in another package.
pub fn extern_function_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let function = crate::package_interface::exported_function_head(db, root, namespace, name)?;
    mint_declared(db, ExternalCallTarget::Free { function })
}

/// The inherent method `name` of the exported class `class`, if any.
pub fn extern_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint_declared(
        db,
        ExternalCallTarget::Method {
            class: class.clone(),
            name: name.clone(),
        },
    )
}

/// The required or default method `method` the exported interface
/// `interface` DECLARES, if any — never a row an implementor provides.
pub fn extern_interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint_declared(
        db,
        ExternalCallTarget::Interface {
            interface: interface.clone(),
            method: method.clone(),
        },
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
        .then(|| {
            ExternFunctionLoc::new(
                db,
                ExternRowAddr::Declared(ExternalCallTarget::Interface {
                    interface: interface.clone(),
                    method: method.clone(),
                }),
            )
        })
}

/// The method `method` the exported impl `block` provides, if any.
pub fn extern_impl_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let addr = ExternRowAddr::ImplProvided {
        package: block.package(db),
        identity: block.identity(db).clone(),
        method: method.clone(),
    };
    extern_row_at(db, &addr)?;
    Some(ExternFunctionLoc::new(db, addr))
}

/// The method `method` the exported `default implements<T> I for T` provides, if any.
pub fn extern_default_impl_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let addr = ExternRowAddr::DefaultImplProvided {
        interface: interface.clone(),
        method: method.clone(),
    };
    extern_row_at(db, &addr)?;
    Some(ExternFunctionLoc::new(db, addr))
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
