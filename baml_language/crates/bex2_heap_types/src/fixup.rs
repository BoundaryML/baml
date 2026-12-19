use baml_type::{RealizedTy, TyTemplate};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{SharedStr, TypeHead, TypeTag};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FixupValue<Target, Text> {
    Address { target: Target, addend: i64 },
    Arena,
    String(Text),
    Template(ImageTypeId),
    Realized(ImageTypeId),
    OwnTag { offset: u32 },
    ForeignTag(Target),
    OwnGlobal { offset: u32 },
    ForeignGlobal(Target),
    OwnTypeIndex(ImageTypeId),
    OwnPackageId,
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
            | Self::OwnPackageId => size_of::<u32>(),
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
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageTypeId(pub u32);
