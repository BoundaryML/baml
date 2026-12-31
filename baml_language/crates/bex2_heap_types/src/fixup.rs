use baml_type::{RealizedTy, TyTemplate};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{SharedStr, TypeHead, TypeTag};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FixupValue<Target, Text> {
    /// A 64-bit little-endian absolute address: that of `target`, plus
    /// `addend`.
    Address {
        target: Target,
        addend: i64,
    },
    Arena,
    /// A `SharedStr`. It is counted and may outlive the arena, so it is
    /// made when the image is placed, and released with the arena.
    String(Text),
    /// A `TyTemplate<TypeHead>`. A type has no fixed layout, so it is built
    /// when the image is placed, and released with the arena.
    Template(ImageTypeId),
    Realized(ImageTypeId),
    /// The `TypeTag` of something the image declares whose tag the compiler
    /// does not know. Whoever places the image gives it a run of tags of
    /// its own, and this is the first of them plus `offset`.
    ///
    /// So the image's tags are ordered as the compiler ordered their
    /// offsets, wherever the run starts. What compares tags relies on it.
    OwnTag {
        offset: u32,
    },
    ForeignTag(Target),
    /// A `u32` global variable slot index allocated by this image (`global_base + offset`).
    OwnGlobal {
        offset: u32,
    },
    ForeignGlobal(Target),
    /// The runtime `u32` type-template index (`type_base + id.0`) for
    /// `baml_rt_eval_type_template` when instantiating a non-ground `TyTemplate`.
    OwnTypeIndex(ImageTypeId),
    /// The runtime `u32` `package_id` allocated for this grafted scion (passed
    /// to `baml_rt_current_package` for `Rvalue::PackageConst(SELF)`).
    OwnPackageId,
    /// The runtime `u32` `package_id` of mounted dependency `dep_idx`
    /// (`ImageDependencyId.0`), passed to `baml_rt_current_package` for
    /// non-root `Rvalue::PackageConst` in grafted scions.
    DependencyPackageId(u32),
}

impl<Target, Text> FixupValue<Target, Text> {
    pub const fn size(&self) -> usize {
        match self {
            Self::Address { .. } | Self::Arena => 8,
            Self::String(_) => size_of::<SharedStr>(),
            Self::Template(_) => size_of::<TyTemplate<TypeHead>>(),
            Self::Realized(_) => size_of::<RealizedTy<TypeHead>>(),
            Self::OwnTag { .. } | Self::ForeignTag(_) => size_of::<TypeTag>(),
            Self::OwnGlobal { .. }
            | Self::ForeignGlobal(_)
            | Self::OwnTypeIndex(_)
            | Self::OwnPackageId
            | Self::DependencyPackageId(_) => size_of::<u32>(),
        }
    }

    pub fn try_map_target<Renamed, E>(
        self,
        rename: impl FnOnce(Target) -> Result<Renamed, E>,
    ) -> Result<FixupValue<Renamed, Text>, E> {
        Ok(match self {
            Self::Address { target, addend } => FixupValue::Address {
                target: rename(target)?,
                addend,
            },
            Self::Arena => FixupValue::Arena,
            Self::String(text) => FixupValue::String(text),
            Self::Template(ty) => FixupValue::Template(ty),
            Self::Realized(ty) => FixupValue::Realized(ty),
            Self::OwnTag { offset } => FixupValue::OwnTag { offset },
            Self::ForeignTag(target) => FixupValue::ForeignTag(rename(target)?),
            Self::OwnGlobal { offset } => FixupValue::OwnGlobal { offset },
            Self::ForeignGlobal(target) => FixupValue::ForeignGlobal(rename(target)?),
            Self::OwnTypeIndex(id) => FixupValue::OwnTypeIndex(id),
            Self::OwnPackageId => FixupValue::OwnPackageId,
            Self::DependencyPackageId(dep) => FixupValue::DependencyPackageId(dep),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageTypeId(pub u32);
