//! `.bmeta` wire schema: [`BcuMeta`] and [`PackageInterface`].
//!
//! Every type here is pure data with deterministic Borsh serialization and no
//! dependency on Salsa or compiler internals.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use baml_base::{ClaimedIdentity, Name, RustPayloadKind};
use baml_type::{
    BuiltinKind, DefaultCompilerHead, FunctionParamTy, Head, Interface, ParamTy, Ty, WireName,
    wire::{Digest, Locator},
};
use indexmap::IndexMap;
use sha2::Digest as _;

/// The version every interface this compiler exports is stamped with.
pub const COMPILER_VERSION: &str = baml_version::CANONICAL_VERSION;

/// A package interface as an artifact carries it (`.bmeta`): the rows, with
/// every head addressed by a slot of the blob's own dependency table.
///
/// The table is the blob's whole view of the world outside the exporting
/// package — a [`Locator::Direct`] entry for EVERY direct non-prelude edge,
/// carrying the digest of the interface the export read, so this blob's
/// digest is Merkle over its dependencies' (a change anywhere in the closure
/// that reaches this package's surface changes it); a [`Locator::Prelude`]
/// entry for each language package a row names; a [`Locator::Transitive`]
/// entry for each further root a row names, identified purely by that
/// transitive dependency's interface digest. A reader binds direct slots by
/// edge + digest and transitive slots directly by digest; no row is ever
/// resolved by a spelling or discovery route, so the same bytes mean the same
/// declarations in every database and across diamond graphs.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct BcuMeta {
    /// What the exporting package's manifest claims it is (BEP-085). Part of
    /// the payload, so the interface digest covers it: the same rows under
    /// another name or version are another interface.
    pub claimed: ClaimedIdentity,
    /// The compiler that exported the interface ([`COMPILER_VERSION`]), in
    /// the payload for the same reason.
    pub compiler_version: String,
    /// Package dependency table:
    /// - `DepSlot(0)` = SELF (implicit, not stored)
    /// - `DepSlot(k)` = `dependencies[k - 1]`
    pub dependencies: Vec<Locator>,
    /// All exported declarations, with every head addressed as [`WireName`].
    pub rows: PackageInterface<WireName>,
}

impl BcuMeta {
    /// Wrap this `.bmeta` payload in a versioned, integrity-checked
    /// [`baml_artifact`] envelope.
    pub fn encode_artifact(&self) -> Result<Vec<u8>, baml_artifact::Error> {
        baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, self)
    }

    /// Validate and decode a `.bmeta` payload from a versioned
    /// [`baml_artifact`] envelope.
    pub fn decode_artifact(bytes: &[u8]) -> Result<Self, baml_artifact::Error> {
        baml_artifact::decode(baml_artifact::ArtifactKind::PackageInterface, bytes)
    }

    /// SHA-256 digest over the canonical Borsh payload of this [`BcuMeta`].
    ///
    /// Matches [`baml_artifact::payload_digest`] on [`Self::encode_artifact`].
    pub fn payload_digest(&self) -> Digest {
        let bytes =
            borsh::to_vec(self).unwrap_or_else(|_| unreachable!("a BcuMeta always serializes"));
        sha2::Sha256::digest(&bytes).into()
    }

    /// Render a deterministic, sigil-free, human-readable text view of this
    /// `.bmeta` artifact using plain BAML syntax.
    pub fn format_text(&self) -> String {
        crate::text::format_bcu_meta(self)
    }
}

impl fmt::Display for BcuMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::text::fmt_bcu_meta(self, f)
    }
}

/// Fully-resolved typed interface for a package.
/// Consumers never touch dependency `ItemTree` or raw `TypeExpr`.
///
/// Serializes with Borsh so package interfaces can cross build and mount
/// boundaries without re-deriving from source. Export maps preserve
/// deterministic source declaration order through serialization.
///
/// Generic over the head like the types it holds: in the database it is
/// root-headed (`DeclName`, the default); on the wire — inside a [`BcuMeta`] —
/// it is slot-headed (`PackageInterface<WireName>`), every head a slot of the
/// blob's own dependency table, bound back to roots through the importing
/// root's edges.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct PackageInterface<N: Head = DefaultCompilerHead> {
    /// All exported types: namespace path -> name -> `ExportedType`
    pub types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<N>>>,
    /// All exported free functions: namespace path -> name -> `ExportedFunction`
    pub functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction<N>>>,
    /// All exported global variables:
    /// namespace path -> name -> `ExportedValue`. A consumer reads one by the
    /// slot its package's `$init` filled.
    pub values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue<N>>>,
    /// Throw sets for all functions in this package (transitive, fully inferred).
    pub throw_sets: FunctionThrowSets<N>,
    /// Complete namespace set, including namespaces whose only declaration is
    /// an interface. A source-less resolver cannot reconstruct this from HIR.
    pub namespaces: BTreeSet<Vec<Name>>,
    /// Every implementation block in this package, normalized to its free,
    /// location-free matching shape. Mounted consumers use these rows in the
    /// same impl registry as source-backed blocks.
    pub impls: Vec<ExportedImpl<N>>,
    /// Declarations of other packages this package exports under names of
    /// its own: namespace path -> name -> the defining declaration (Rust's
    /// `pub use`). An entry is a name only, never a row: a consumer that
    /// looks the name up reads the defining package's row, and the
    /// declaration's identity is the defining pair, so two packages
    /// re-exporting one declaration name one type. A name is exported once: as
    /// a row or as a re-export.
    pub reexports: IndexMap<Vec<Name>, IndexMap<Name, ReExport<N>>>,
}

impl<N: Head> Default for PackageInterface<N> {
    fn default() -> Self {
        Self {
            types: IndexMap::new(),
            functions: IndexMap::new(),
            values: IndexMap::new(),
            throw_sets: FunctionThrowSets::default(),
            namespaces: BTreeSet::new(),
            impls: Vec::new(),
            reexports: IndexMap::new(),
        }
    }
}

impl<N: Head> PackageInterface<N> {
    /// This interface with every head replaced by what `f` resolves it to,
    /// failing on the first head `f` rejects: the one operation that moves an
    /// interface between the database's root-headed form and the wire's
    /// slot-headed form.
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<PackageInterface<M>, E> {
        Ok(PackageInterface {
            types: self
                .types
                .iter()
                .map(|(ns, items)| {
                    Ok((
                        ns.clone(),
                        items
                            .iter()
                            .map(|(name, ty)| Ok((name.clone(), ty.try_map_heads(f)?)))
                            .collect::<Result<IndexMap<_, _>, E>>()?,
                    ))
                })
                .collect::<Result<IndexMap<_, _>, E>>()?,
            functions: self
                .functions
                .iter()
                .map(|(ns, items)| {
                    Ok((
                        ns.clone(),
                        items
                            .iter()
                            .map(|(name, function)| Ok((name.clone(), function.try_map_heads(f)?)))
                            .collect::<Result<IndexMap<_, _>, E>>()?,
                    ))
                })
                .collect::<Result<IndexMap<_, _>, E>>()?,
            values: self
                .values
                .iter()
                .map(|(ns, items)| {
                    Ok((
                        ns.clone(),
                        items
                            .iter()
                            .map(|(name, value)| Ok((name.clone(), value.try_map_heads(f)?)))
                            .collect::<Result<IndexMap<_, _>, E>>()?,
                    ))
                })
                .collect::<Result<IndexMap<_, _>, E>>()?,
            throw_sets: self.throw_sets.try_map_heads(f)?,
            namespaces: self.namespaces.clone(),
            impls: self
                .impls
                .iter()
                .map(|row| row.try_map_heads(f))
                .collect::<Result<Vec<_>, E>>()?,
            reexports: self
                .reexports
                .iter()
                .map(|(ns, items)| {
                    Ok((
                        ns.clone(),
                        items
                            .iter()
                            .map(|(name, reexport)| Ok((name.clone(), reexport.try_map_heads(f)?)))
                            .collect::<Result<IndexMap<_, _>, E>>()?,
                    ))
                })
                .collect::<Result<IndexMap<_, _>, E>>()?,
        })
    }

    /// Look up a type by explicit namespace and item name.
    ///
    /// Single hash lookup — no split-loop ambiguity.
    pub fn lookup_type(&self, namespace: &[Name], item: &Name) -> Option<&ExportedType<N>> {
        self.types.get(namespace)?.get(item)
    }

    /// Look up a function by explicit namespace and item name.
    pub fn lookup_function(&self, namespace: &[Name], item: &Name) -> Option<&ExportedFunction<N>> {
        self.functions.get(namespace)?.get(item)
    }

    /// Look up an exported top-level binding by explicit namespace and name.
    pub fn lookup_value(&self, namespace: &[Name], item: &Name) -> Option<&ExportedValue<N>> {
        self.values.get(namespace)?.get(item)
    }

    /// The re-export at `namespace.item`, if the package exports one there.
    pub fn lookup_reexport(&self, namespace: &[Name], item: &Name) -> Option<&ReExport<N>> {
        self.reexports.get(namespace)?.get(item)
    }
}

/// What a re-export names: a type declaration, or a free function.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ReExport<N: Head = DefaultCompilerHead> {
    Type(N),
    Function(N),
}

impl<N: Head> ReExport<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ReExport<M>, E> {
        Ok(match self {
            Self::Type(of) => ReExport::Type(f(of)?),
            Self::Function(of) => ReExport::Function(f(of)?),
        })
    }

    /// The declaration named, whichever kind.
    pub fn of(&self) -> &N {
        match self {
            Self::Type(of) | Self::Function(of) => of,
        }
    }
}

fn try_map_interfaces<N: Head, M: Head, E>(
    interfaces: &[Interface<N>],
    f: &mut impl FnMut(&N) -> Result<M, E>,
) -> Result<Vec<Interface<M>>, E> {
    interfaces
        .iter()
        .map(|interface| interface.try_map_heads(f))
        .collect()
}

fn try_map_bounds<N: Head, M: Head, E>(
    bounds: &[Vec<Interface<N>>],
    f: &mut impl FnMut(&N) -> Result<M, E>,
) -> Result<Vec<Vec<Interface<M>>>, E> {
    bounds
        .iter()
        .map(|bounds| try_map_interfaces(bounds, f))
        .collect()
}

fn try_map_fields<N: Head, M: Head, E>(
    fields: &[(Name, Ty<N>, ExportedFieldAttrs)],
    f: &mut impl FnMut(&N) -> Result<M, E>,
) -> Result<Vec<(Name, Ty<M>, ExportedFieldAttrs)>, E> {
    fields
        .iter()
        .map(|(name, ty, attrs)| Ok((name.clone(), ty.try_map_heads(f)?, attrs.clone())))
        .collect()
}

fn try_map_functions<N: Head, M: Head, E>(
    functions: &[ExportedFunction<N>],
    f: &mut impl FnMut(&N) -> Result<M, E>,
) -> Result<Vec<ExportedFunction<M>>, E> {
    functions
        .iter()
        .map(|function| function.try_map_heads(f))
        .collect()
}

/// What an exported class holds: its fields, or Rust-owned state in their
/// place. A class has one or the other, never both.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedClassBody<N: Head = DefaultCompilerHead> {
    /// A plain class: its fields, in declaration order.
    Fields(Vec<(Name, Ty<N>, ExportedFieldAttrs)>),
    /// A `rust class`: its state lives in Rust, of this kind, and only
    /// its own functions create an instance, so a dependent may not write a
    /// literal of it.
    RustType(RustPayloadKind),
}

impl<N: Head> ExportedClassBody<N> {
    /// The fields, of which a `rust class` has none.
    pub fn fields(&self) -> &[(Name, Ty<N>, ExportedFieldAttrs)] {
        match self {
            Self::Fields(fields) => fields,
            Self::RustType(_) => &[],
        }
    }

    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedClassBody<M>, E> {
        Ok(match self {
            Self::Fields(fields) => ExportedClassBody::Fields(try_map_fields(fields, f)?),
            Self::RustType(kind) => ExportedClassBody::RustType(*kind),
        })
    }
}

/// A type exported from a package.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedType<N: Head = DefaultCompilerHead> {
    Class {
        qtn: N,
        body: ExportedClassBody<N>,
        methods: Vec<ExportedFunction<N>>,
        generic_params: Vec<ParamTy>,
        generic_param_bounds: Vec<Vec<Interface<N>>>,
        /// True iff the class declares an in-body `implements baml.panics.Panic {}`.
        is_panic: bool,
    },
    Enum {
        qtn: N,
        variants: Vec<Name>,
    },
    TypeAlias {
        qtn: N,
        resolved: Ty<N>,
    },
    Interface {
        qtn: N,
        self_param: ParamTy,
        generic_params: Vec<ParamTy>,
        param_bounds: Vec<Vec<Interface<N>>>,
        /// Transitive `requires` closure at identity arguments with symbolic
        /// `Self`; cycle-safe and duplicate-free.
        requires: Vec<Interface<N>>,
        associated_types: Vec<ExportedAssociatedType<N>>,
        fields: Vec<(Name, Ty<N>, ExportedFieldAttrs)>,
        required_methods: Vec<ExportedFunction<N>>,
        default_methods: Vec<ExportedFunction<N>>,
        /// True when the interface carries `//baml:in_class_only`.
        in_class_only: bool,
    },
}

impl<N: Head> ExportedType<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedType<M>, E> {
        Ok(match self {
            Self::Class {
                qtn,
                body,
                methods,
                generic_params,
                generic_param_bounds,
                is_panic,
            } => ExportedType::Class {
                qtn: f(qtn)?,
                body: body.try_map_heads(f)?,
                methods: try_map_functions(methods, f)?,
                generic_params: generic_params.clone(),
                generic_param_bounds: try_map_bounds(generic_param_bounds, f)?,
                is_panic: *is_panic,
            },
            Self::Enum { qtn, variants } => ExportedType::Enum {
                qtn: f(qtn)?,
                variants: variants.clone(),
            },
            Self::TypeAlias { qtn, resolved } => ExportedType::TypeAlias {
                qtn: f(qtn)?,
                resolved: resolved.try_map_heads(f)?,
            },
            Self::Interface {
                qtn,
                self_param,
                generic_params,
                param_bounds,
                requires,
                associated_types,
                fields,
                required_methods,
                default_methods,
                in_class_only,
            } => ExportedType::Interface {
                qtn: f(qtn)?,
                self_param: self_param.clone(),
                generic_params: generic_params.clone(),
                param_bounds: try_map_bounds(param_bounds, f)?,
                requires: try_map_interfaces(requires, f)?,
                associated_types: associated_types
                    .iter()
                    .map(|assoc| assoc.try_map_heads(f))
                    .collect::<Result<Vec<_>, E>>()?,
                fields: try_map_fields(fields, f)?,
                required_methods: try_map_functions(required_methods, f)?,
                default_methods: try_map_functions(default_methods, f)?,
                in_class_only: *in_class_only,
            },
        })
    }

    /// Convert to a [`Ty`] (for type resolution results).
    pub fn to_ty(&self) -> Ty<N> {
        match self {
            // Declared generics live on the type as `TypeVar` args (an
            // unspecialized generic class is `Foo<T>`), not on the name.
            ExportedType::Class {
                qtn,
                generic_params,
                ..
            } => Ty::Class(
                qtn.clone(),
                generic_params
                    .iter()
                    .map(|p| Ty::TypeVar(p.clone()))
                    .collect(),
            ),
            ExportedType::Enum { qtn, .. } => Ty::Enum(qtn.clone()),
            ExportedType::TypeAlias { qtn, .. } => Ty::TypeAlias(qtn.clone()),
            ExportedType::Interface { qtn, .. } => {
                Ty::Interface(qtn.clone(), Box::new([]), Box::new([]))
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedFieldAttrs {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedAssociatedType<N: Head = DefaultCompilerHead> {
    pub name: Name,
    pub bound: Option<Interface<N>>,
    pub default: Option<Ty<N>>,
}

impl<N: Head> ExportedAssociatedType<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedAssociatedType<M>, E> {
        Ok(ExportedAssociatedType {
            name: self.name.clone(),
            bound: self
                .bound
                .as_ref()
                .map(|bound| bound.try_map_heads(f))
                .transpose()?,
            default: self
                .default
                .as_ref()
                .map(|default| default.try_map_heads(f))
                .transpose()?,
        })
    }
}

/// A location-free implementation block. All types are lowered over
/// `generic_params`; matching binds those rigid parameters exactly as the
/// source registry binds an `ImplFacts` row.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedImpl<N: Head = DefaultCompilerHead> {
    pub interface: Interface<N>,
    pub for_ty_pattern: Ty<N>,
    pub generic_params: Vec<ParamTy>,
    pub param_bounds: Vec<Vec<Interface<N>>>,
    pub associated_types: Vec<(Name, Ty<N>)>,
    pub field_links: Vec<(Name, Name)>,
    pub origin: ExportedImplOrigin<N>,
    pub methods: Vec<ExportedFunction<N>>,
}

impl<N: Head> ExportedImpl<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedImpl<M>, E> {
        Ok(ExportedImpl {
            interface: self.interface.try_map_heads(f)?,
            for_ty_pattern: self.for_ty_pattern.try_map_heads(f)?,
            generic_params: self.generic_params.clone(),
            param_bounds: try_map_bounds(&self.param_bounds, f)?,
            associated_types: self
                .associated_types
                .iter()
                .map(|(name, ty)| Ok((name.clone(), ty.try_map_heads(f)?)))
                .collect::<Result<Vec<_>, E>>()?,
            field_links: self.field_links.clone(),
            origin: match &self.origin {
                ExportedImplOrigin::InBodyClass { class_qtn } => ExportedImplOrigin::InBodyClass {
                    class_qtn: f(class_qtn)?,
                },
                ExportedImplOrigin::OutOfBody => ExportedImplOrigin::OutOfBody,
            },
            methods: try_map_functions(&self.methods, f)?,
        })
    }
}

/// Source provenance is retained only for diagnostics. Resolution and
/// dispatch deliberately treat both forms identically.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedImplOrigin<N: Head = DefaultCompilerHead> {
    InBodyClass { class_qtn: N },
    OutOfBody,
}

/// A top-level global variable exported from a package. Only its type crosses
/// the boundary; its value lives in the slot the exporting package's `$init`
/// fills, which a consumer imports by path.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedValue<N: Head = DefaultCompilerHead> {
    pub name: Name,
    /// The type every reader sees: the annotation, or the initializer's
    /// widened type.
    pub ty: Ty<N>,
}

impl<N: Head> ExportedValue<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedValue<M>, E> {
        Ok(ExportedValue {
            name: self.name.clone(),
            ty: self.ty.try_map_heads(f)?,
        })
    }
}

/// A function exported from a package (free function or method).
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedFunction<N: Head = DefaultCompilerHead> {
    pub name: Name,
    pub params: Vec<FunctionParamTy<N>>,
    pub return_type: Ty<N>,
    pub callable_throws: Ty<N>,
    /// Function-level generic parameters, including any synthetic callback
    /// effect parameters introduced by bounded signature elaboration.
    pub generic_params: Vec<ParamTy>,
    pub generic_param_bounds: Vec<Vec<Interface<N>>>,
    pub builtin_kind: Option<BuiltinKind>,
    pub target: ExternalCallTarget<N>,
    pub linkability: ExternalLinkability,
}

impl<N: Head> ExportedFunction<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedFunction<M>, E> {
        Ok(ExportedFunction {
            name: self.name.clone(),
            params: self
                .params
                .iter()
                .map(|param| param.try_map_heads(f))
                .collect::<Result<Vec<_>, E>>()?,
            return_type: self.return_type.try_map_heads(f)?,
            callable_throws: self.callable_throws.try_map_heads(f)?,
            generic_params: self.generic_params.clone(),
            generic_param_bounds: try_map_bounds(&self.generic_param_bounds, f)?,
            builtin_kind: self.builtin_kind,
            target: self.target.try_map_heads(f)?,
            linkability: self.linkability,
        })
    }
}

/// The stable, source-location-free identity of a callable exported across a
/// package boundary. These names are exactly the material MIR needs to build
/// its linked item reference; consumers must never fabricate a `FunctionLoc`
/// for a source-less package.
#[derive(Debug, Clone, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExternalCallTarget<N: Head = DefaultCompilerHead> {
    /// A free function, named as an item: its package (the head's root at
    /// compile time, a slot on the wire), namespace, and name.
    Free { function: N },
    /// A class-inherent method: the owning class as a head, and the method.
    Method { class: N, name: Name },
    /// An interface method: the interface as a head, and the method.
    Interface { interface: N, method: Name },
}

impl<N: Head> ExternalCallTarget<N> {
    /// This target with every head replaced by what `f` resolves it to: the
    /// one operation that moves a target between the database's root-headed
    /// form and the wire's slot-headed form.
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExternalCallTarget<M>, E> {
        Ok(match self {
            Self::Free { function } => ExternalCallTarget::Free {
                function: f(function)?,
            },
            Self::Method { class, name } => ExternalCallTarget::Method {
                class: f(class)?,
                name: name.clone(),
            },
            Self::Interface { interface, method } => ExternalCallTarget::Interface {
                interface: f(interface)?,
                method: method.clone(),
            },
        })
    }
}

/// Whether an exported callable has a symbol that a source-less consumer may
/// link. Builtin bodies currently require source-owned lowering and therefore
/// remain deliberately reserved until a builtin supplies an explicit ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExternalLinkability {
    Linkable,
    ReservedBuiltin,
}

/// One throw fact: a single (leaf) thrown type.
pub type ThrowFact<N = DefaultCompilerHead> = Ty<N>;

/// Per-package throw sets, keyed by the dotted function key
/// ([`throw_set_key`]). Derived from `callable_throws` — the transitive
/// caller-facing surface — so `direct` and `transitive` coincide here.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct FunctionThrowSets<N: Head = DefaultCompilerHead> {
    pub direct: BTreeMap<Name, BTreeSet<ThrowFact<N>>>,
    pub transitive: BTreeMap<Name, BTreeSet<ThrowFact<N>>>,
}

impl<N: Head> Default for FunctionThrowSets<N> {
    fn default() -> Self {
        Self {
            direct: BTreeMap::new(),
            transitive: BTreeMap::new(),
        }
    }
}

impl<N: Head> FunctionThrowSets<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<FunctionThrowSets<M>, E> {
        Ok(FunctionThrowSets {
            direct: try_map_throw_sets(&self.direct, f)?,
            transitive: try_map_throw_sets(&self.transitive, f)?,
        })
    }

    pub fn transitive_for(&self, key: &Name) -> Option<&BTreeSet<ThrowFact<N>>> {
        self.transitive.get(key)
    }
}

fn try_map_throw_sets<N: Head, M: Head, E>(
    sets: &BTreeMap<Name, BTreeSet<ThrowFact<N>>>,
    f: &mut impl FnMut(&N) -> Result<M, E>,
) -> Result<BTreeMap<Name, BTreeSet<ThrowFact<M>>>, E> {
    sets.iter()
        .map(|(key, facts)| {
            Ok((
                key.clone(),
                facts
                    .iter()
                    .map(|fact| fact.try_map_heads(f))
                    .collect::<Result<BTreeSet<_>, E>>()?,
            ))
        })
        .collect()
}

/// Build the throw-set lookup key for a function given its namespace path
/// and short name: the short name alone at top level, dotted otherwise.
pub fn throw_set_key(namespace_path: &[Name], short_name: &Name) -> Name {
    if namespace_path.is_empty() {
        short_name.clone()
    } else {
        let mut parts: Vec<&str> = namespace_path.iter().map(Name::as_str).collect();
        parts.push(short_name.as_str());
        Name::new(parts.join("."))
    }
}
