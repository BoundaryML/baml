use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use baml_base::{ClaimedIdentity, Name, RustPayloadKind};
use baml_type::{
    BuiltinKind, DefaultCompilerHead, FunctionParamTy, Head, Interface, ParamTy, Ty, WireName,
    wire::Dependencies,
};
use indexmap::IndexMap;

pub const COMPILER_VERSION: &str = baml_version::CANONICAL_VERSION;

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize)]
pub struct BcuMeta {
    pub claimed: ClaimedIdentity,
    pub compiler_version: String,
    pub dependencies: Dependencies,
    pub rows: PackageInterface<WireName>,
}

impl borsh::BorshDeserialize for BcuMeta {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let meta = Self {
            claimed: borsh::BorshDeserialize::deserialize_reader(reader)?,
            compiler_version: borsh::BorshDeserialize::deserialize_reader(reader)?,
            dependencies: borsh::BorshDeserialize::deserialize_reader(reader)?,
            rows: borsh::BorshDeserialize::deserialize_reader(reader)?,
        };
        match meta.dependencies.arrangement_fault() {
            None => Ok(meta),
            Some(fault) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the interface is not in deterministic form: {fault}"),
            )),
        }
    }
}

artifact_methods!(BcuMeta, PackageInterface, ".bmeta");

impl BcuMeta {
    pub fn format_text(&self) -> String {
        crate::text::format_bcu_meta(self)
    }
}

impl fmt::Display for BcuMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::text::fmt_bcu_meta(self, f)
    }
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct PackageInterface<N: Head = DefaultCompilerHead> {
    pub types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<N>>>,
    pub functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction<N>>>,
    pub values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue<N>>>,
    pub throw_sets: FunctionThrowSets<N>,
    pub namespaces: BTreeSet<Vec<Name>>,
    pub impls: Vec<ExportedImpl<N>>,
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
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<PackageInterface<M>, E> {
        MapHeads::try_map_heads(self, f)
    }

    pub fn lookup_type(&self, namespace: &[Name], item: &Name) -> Option<&ExportedType<N>> {
        self.types.get(namespace)?.get(item)
    }

    pub fn lookup_function(&self, namespace: &[Name], item: &Name) -> Option<&ExportedFunction<N>> {
        self.functions.get(namespace)?.get(item)
    }

    pub fn lookup_value(&self, namespace: &[Name], item: &Name) -> Option<&ExportedValue<N>> {
        self.values.get(namespace)?.get(item)
    }

    pub fn lookup_reexport(&self, namespace: &[Name], item: &Name) -> Option<&ReExport<N>> {
        self.reexports.get(namespace)?.get(item)
    }
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ReExport<N: Head = DefaultCompilerHead> {
    Type(N),
    Function(N),
}

impl<N: Head, M: Head> MapHeads<N, M> for ReExport<N> {
    type Out = ReExport<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<ReExport<M>, E> {
        Ok(match self {
            Self::Type(of) => ReExport::Type(f(of)?),
            Self::Function(of) => ReExport::Function(f(of)?),
        })
    }
}

impl<N: Head> ReExport<N> {
    pub fn of(&self) -> &N {
        match self {
            Self::Type(of) | Self::Function(of) => of,
        }
    }
}

trait MapHeads<N: Head, M: Head> {
    type Out;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E>;
}

macro_rules! map_heads_by_family {
    ($($ty:ident),*) => {$(
        impl<N: Head, M: Head> MapHeads<N, M> for $ty<N> {
            type Out = $ty<M>;
            fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<$ty<M>, E> {
                $ty::try_map_heads(self, f)
            }
        }
    )*};
}

map_heads_by_family!(Ty, Interface, FunctionParamTy);

macro_rules! map_heads_by_fields {
    ($ty:ident { $($mapped:ident),* ; $($cloned:ident),* }) => {
        impl<N: Head, M: Head> MapHeads<N, M> for $ty<N> {
            type Out = $ty<M>;
            fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<$ty<M>, E> {
                Ok($ty {
                    $($mapped: MapHeads::try_map_heads(&self.$mapped, f)?,)*
                    $($cloned: self.$cloned.clone(),)*
                })
            }
        }
    };
}

map_heads_by_fields!(PackageInterface { types, functions, values, throw_sets, impls, reexports; namespaces });
map_heads_by_fields!(ExportedAssociatedType { bound, default; name });
map_heads_by_fields!(ExportedImpl {
    interface, for_ty_pattern, param_bounds, associated_types, origin, methods;
    generic_params, field_links
});
map_heads_by_fields!(ExportedValue { ty; name });
map_heads_by_fields!(ExportedFunction {
    params, return_type, callable_throws, generic_param_bounds, target;
    name, generic_params, builtin_kind, linkability
});
map_heads_by_fields!(FunctionThrowSets { direct, transitive; });

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for Vec<T> {
    type Out = Vec<T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter().map(|item| item.try_map_heads(f)).collect()
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for Option<T> {
    type Out = Option<T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.as_ref().map(|item| item.try_map_heads(f)).transpose()
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for BTreeSet<T>
where
    T::Out: Ord,
{
    type Out = BTreeSet<T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter().map(|item| item.try_map_heads(f)).collect()
    }
}

impl<N: Head, M: Head, K: Clone + std::hash::Hash + Eq, T: MapHeads<N, M>> MapHeads<N, M>
    for IndexMap<K, T>
{
    type Out = IndexMap<K, T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter()
            .map(|(key, item)| Ok((key.clone(), item.try_map_heads(f)?)))
            .collect()
    }
}

impl<N: Head, M: Head, K: Clone + Ord, T: MapHeads<N, M>> MapHeads<N, M> for BTreeMap<K, T> {
    type Out = BTreeMap<K, T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter()
            .map(|(key, item)| Ok((key.clone(), item.try_map_heads(f)?)))
            .collect()
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for (Name, T) {
    type Out = (Name, T::Out);
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok((self.0.clone(), self.1.try_map_heads(f)?))
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for (Name, T, ExportedFieldAttrs) {
    type Out = (Name, T::Out, ExportedFieldAttrs);
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok((self.0.clone(), self.1.try_map_heads(f)?, self.2.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedClassBody<N: Head = DefaultCompilerHead> {
    Fields(Vec<(Name, Ty<N>, ExportedFieldAttrs)>),
    RustType(RustPayloadKind),
}

impl<N: Head> ExportedClassBody<N> {
    pub fn fields(&self) -> &[(Name, Ty<N>, ExportedFieldAttrs)] {
        match self {
            Self::Fields(fields) => fields,
            Self::RustType(_) => &[],
        }
    }

    pub const fn is_rust_type(&self) -> bool {
        matches!(self, Self::RustType(_))
    }
}

impl<N: Head, M: Head> MapHeads<N, M> for ExportedClassBody<N> {
    type Out = ExportedClassBody<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok(match self {
            Self::Fields(fields) => ExportedClassBody::Fields(fields.try_map_heads(f)?),
            Self::RustType(kind) => ExportedClassBody::RustType(*kind),
        })
    }
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedType<N: Head = DefaultCompilerHead> {
    Class {
        qtn: N,
        body: ExportedClassBody<N>,
        methods: Vec<ExportedFunction<N>>,
        generic_params: Vec<ParamTy>,
        generic_param_bounds: Vec<Vec<Interface<N>>>,
        is_panic: bool,
    },
    Enum {
        qtn: N,
        variants: Vec<Name>,
    },
    TypeAlias {
        qtn: N,
        generic_params: Vec<ParamTy>,
        generic_param_bounds: Vec<Vec<Interface<N>>>,
        resolved: Ty<N>,
    },
    Interface {
        qtn: N,
        self_param: ParamTy,
        generic_params: Vec<ParamTy>,
        param_bounds: Vec<Vec<Interface<N>>>,
        requires: Vec<Interface<N>>,
        associated_types: Vec<ExportedAssociatedType<N>>,
        fields: Vec<(Name, Ty<N>, ExportedFieldAttrs)>,
        required_methods: Vec<ExportedFunction<N>>,
        default_methods: Vec<ExportedFunction<N>>,
        in_class_only: bool,
    },
}

impl<N: Head, M: Head> MapHeads<N, M> for ExportedType<N> {
    type Out = ExportedType<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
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
                methods: methods.try_map_heads(f)?,
                generic_params: generic_params.clone(),
                generic_param_bounds: generic_param_bounds.try_map_heads(f)?,
                is_panic: *is_panic,
            },
            Self::Enum { qtn, variants } => ExportedType::Enum {
                qtn: f(qtn)?,
                variants: variants.clone(),
            },
            Self::TypeAlias {
                qtn,
                generic_params,
                generic_param_bounds,
                resolved,
            } => ExportedType::TypeAlias {
                qtn: f(qtn)?,
                generic_params: generic_params.clone(),
                generic_param_bounds: generic_param_bounds.try_map_heads(f)?,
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
                param_bounds: param_bounds.try_map_heads(f)?,
                requires: requires.try_map_heads(f)?,
                associated_types: associated_types.try_map_heads(f)?,
                fields: fields.try_map_heads(f)?,
                required_methods: required_methods.try_map_heads(f)?,
                default_methods: default_methods.try_map_heads(f)?,
                in_class_only: *in_class_only,
            },
        })
    }
}

impl<N: Head> ExportedType<N> {
    pub fn to_ty(&self) -> Ty<N> {
        match self {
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
            ExportedType::TypeAlias {
                qtn,
                generic_params,
                ..
            } => {
                if generic_params.is_empty() {
                    Ty::TypeAlias(qtn.clone())
                } else {
                    Ty::GenericTypeAlias(
                        qtn.clone(),
                        generic_params
                            .iter()
                            .map(|p| Ty::TypeVar(p.clone()))
                            .collect(),
                    )
                }
            }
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
        MapHeads::try_map_heads(self, f)
    }
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedImplOrigin<N: Head = DefaultCompilerHead> {
    InBodyClass { class_qtn: N },
    OutOfBody,
}

impl<N: Head, M: Head> MapHeads<N, M> for ExportedImplOrigin<N> {
    type Out = ExportedImplOrigin<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok(match self {
            Self::InBodyClass { class_qtn } => ExportedImplOrigin::InBodyClass {
                class_qtn: f(class_qtn)?,
            },
            Self::OutOfBody => ExportedImplOrigin::OutOfBody,
        })
    }
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedValue<N: Head = DefaultCompilerHead> {
    pub name: Name,
    pub ty: Ty<N>,
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedFunction<N: Head = DefaultCompilerHead> {
    pub name: Name,
    pub params: Vec<FunctionParamTy<N>>,
    pub return_type: Ty<N>,
    pub callable_throws: Ty<N>,
    pub generic_params: Vec<ParamTy>,
    pub generic_param_bounds: Vec<Vec<Interface<N>>>,
    pub builtin_kind: Option<BuiltinKind>,
    pub target: ExternalCallTarget<N>,
    pub linkability: ExternalLinkability,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExternalCallTarget<N: Head = DefaultCompilerHead> {
    Free { function: N },
    Method { class: N, name: Name },
    Interface { interface: N, method: Name },
}

impl<N: Head, M: Head> MapHeads<N, M> for ExternalCallTarget<N> {
    type Out = ExternalCallTarget<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExternalLinkability {
    Linkable,
    ReservedBuiltin,
}

pub type ThrowFact<N = DefaultCompilerHead> = Ty<N>;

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
    pub fn transitive_for(&self, key: &Name) -> Option<&BTreeSet<ThrowFact<N>>> {
        self.transitive.get(key)
    }
}

pub fn throw_set_key(namespace_path: &[Name], short_name: &Name) -> Name {
    if namespace_path.is_empty() {
        short_name.clone()
    } else {
        let mut parts: Vec<&str> = namespace_path.iter().map(Name::as_str).collect();
        parts.push(short_name.as_str());
        Name::new(parts.join("."))
    }
}
