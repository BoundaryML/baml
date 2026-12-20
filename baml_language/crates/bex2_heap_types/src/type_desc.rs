//! A type as an arena image describes it.
//!
//! A `TyTemplate` or `RealizedTy` has no fixed layout, so an image cannot
//! hold one as bytes. It holds a [`TypeDesc`] instead, and whoever places
//! the image builds the type from it.

use baml_type::FunctionParamMode;
use borsh::{BorshDeserialize, BorshSerialize};

use crate::ImageTypeId;

/// A type, in terms of the image's other types and of the declarations it
/// names.
///
/// `Head` is how a declaration is named. Like a
/// [`FixupValue`](crate::FixupValue)'s target, it is named differently
/// while an image is being defined (a [`Symbol`](crate::Symbol)) and once
/// it is laid out. Either way it is the declaration itself and not its
/// number among the image's own, so that it can come to name one of a
/// package the image depends on. A laid-out image has no way to say that
/// yet: there, a head is one of the image's own declarations.
///
/// A `TypeArgRef` or `AssociatedTypeProjection` is only meaningful in a
/// template.
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum TypeDesc<Head> {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    BigInt,
    Class {
        class: Head,
        type_args: Vec<ImageTypeId>,
    },
    Enum(Head),
    EnumVariant {
        of: Head,
        name: String,
    },
    Interface {
        interface: Head,
        type_args: Vec<ImageTypeId>,
        assoc_bindings: Vec<(String, ImageTypeId)>,
    },
    TypeAlias(Head),
    Array(ImageTypeId),
    Map {
        key: ImageTypeId,
        value: ImageTypeId,
    },
    Tuple(Vec<ImageTypeId>),
    Optional(ImageTypeId),
    Union(Vec<ImageTypeId>),
    LiteralInt(i64),
    LiteralBool(bool),
    LiteralString(String),
    /// The float's bits (`f64::to_bits`).
    LiteralFloat(u64),
    /// In base ten.
    LiteralBigInt(String),
    Function {
        params: Vec<FunctionParamDesc>,
        ret: ImageTypeId,
        throws: ImageTypeId,
    },
    Future {
        ok: ImageTypeId,
        throws: ImageTypeId,
    },
    Resource,
    PromptAst,
    Unknown,
    Never,
    Type,
    /// The type argument in this slot of whatever the template is
    /// instantiated for.
    TypeArgRef(u32),
    /// `(base as interface<args, assoc>).member`, not yet resolved.
    AssociatedTypeProjection {
        base: ImageTypeId,
        interface: Head,
        interface_args: Vec<ImageTypeId>,
        interface_assoc: Vec<(String, ImageTypeId)>,
        member: String,
    },
}

/// A parameter of a [`TypeDesc::Function`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct FunctionParamDesc {
    pub name: Option<String>,
    pub ty: ImageTypeId,
    pub mode: FunctionParamMode,
}

impl<Head> TypeDesc<Head> {
    /// The same type with the declaration it names, if it names one,
    /// renamed by `rename`, which may have no name for it.
    pub fn try_map_head<Renamed, E>(
        self,
        rename: impl FnOnce(Head) -> Result<Renamed, E>,
    ) -> Result<TypeDesc<Renamed>, E> {
        Ok(match self {
            Self::Null => TypeDesc::Null,
            Self::Bool => TypeDesc::Bool,
            Self::Int => TypeDesc::Int,
            Self::Float => TypeDesc::Float,
            Self::String => TypeDesc::String,
            Self::Bytes => TypeDesc::Bytes,
            Self::BigInt => TypeDesc::BigInt,
            Self::Class { class, type_args } => TypeDesc::Class {
                class: rename(class)?,
                type_args,
            },
            Self::Enum(head) => TypeDesc::Enum(rename(head)?),
            Self::EnumVariant { of, name } => TypeDesc::EnumVariant {
                of: rename(of)?,
                name,
            },
            Self::Interface {
                interface,
                type_args,
                assoc_bindings,
            } => TypeDesc::Interface {
                interface: rename(interface)?,
                type_args,
                assoc_bindings,
            },
            Self::TypeAlias(head) => TypeDesc::TypeAlias(rename(head)?),
            Self::Array(element) => TypeDesc::Array(element),
            Self::Map { key, value } => TypeDesc::Map { key, value },
            Self::Tuple(elements) => TypeDesc::Tuple(elements),
            Self::Optional(inner) => TypeDesc::Optional(inner),
            Self::Union(members) => TypeDesc::Union(members),
            Self::LiteralInt(value) => TypeDesc::LiteralInt(value),
            Self::LiteralBool(value) => TypeDesc::LiteralBool(value),
            Self::LiteralString(value) => TypeDesc::LiteralString(value),
            Self::LiteralFloat(bits) => TypeDesc::LiteralFloat(bits),
            Self::LiteralBigInt(value) => TypeDesc::LiteralBigInt(value),
            Self::Function {
                params,
                ret,
                throws,
            } => TypeDesc::Function {
                params,
                ret,
                throws,
            },
            Self::Future { ok, throws } => TypeDesc::Future { ok, throws },
            Self::Resource => TypeDesc::Resource,
            Self::PromptAst => TypeDesc::PromptAst,
            Self::Unknown => TypeDesc::Unknown,
            Self::Never => TypeDesc::Never,
            Self::Type => TypeDesc::Type,
            Self::TypeArgRef(slot) => TypeDesc::TypeArgRef(slot),
            Self::AssociatedTypeProjection {
                base,
                interface,
                interface_args,
                interface_assoc,
                member,
            } => TypeDesc::AssociatedTypeProjection {
                base,
                interface: rename(interface)?,
                interface_args,
                interface_assoc,
                member,
            },
        })
    }
}
