use std::num::NonZeroU64;

use baml_type::RealizedTy;

use crate::{ObjectHeader, ObjectLayout, TypeHead};

#[derive(crate::Bake)]
#[bake(object_layout = Type)]
#[repr(C, align(16))]
pub struct TypeObject {
    pub(crate) header: ObjectHeader,
    pub canonical_id: Option<NonZeroU64>,
    pub ty: RealizedTy<TypeHead>,
}

impl TypeObject {
    pub const fn new(canonical_id: Option<NonZeroU64>, ty: RealizedTy<TypeHead>) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Type),
            canonical_id,
            ty,
        }
    }
}
