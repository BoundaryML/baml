use std::num::NonZeroU64;

use baml_type::RealizedTy;

use crate::{ObjectHeader, ObjectLayout, TypeHead};

/// Byte offset of [`TypeObject::canonical_id`] (`Option<NonZeroU64>`).
pub const TYPE_OBJECT_CANONICAL_ID_OFFSET: usize = std::mem::offset_of!(TypeObject, canonical_id);

/// Canonical `TypeObject::canonical_id` values for pairwise-disjoint primitive
/// types (`92..=99`), placed immediately adjacent to `baml_type::typetag::CLASS_BASE`
/// (`100`) so mixed primitive + nominal generic-arg switches (e.g.
/// `Id<int> | Id<A> | Id<B> | ...`) stay dense enough for a single `br_table`.
pub const TYPE_CANONICAL_ID_NULL: u64 = 92;
pub const TYPE_CANONICAL_ID_BOOL: u64 = 93;
pub const TYPE_CANONICAL_ID_INT: u64 = 94;
pub const TYPE_CANONICAL_ID_FLOAT: u64 = 95;
pub const TYPE_CANONICAL_ID_STRING: u64 = 96;
pub const TYPE_CANONICAL_ID_UINT8ARRAY: u64 = 97;
pub const TYPE_CANONICAL_ID_BIGINT: u64 = 98;
pub const TYPE_CANONICAL_ID_TYPE: u64 = 99;
pub const TYPE_CANONICAL_ID_NOMINAL_MIN: u64 = 100;

/// Compute the deterministic non-zero canonical tag for pairwise-disjoint
/// concrete types (`Null..Type`, non-generic `Class(head, [])`, and `Enum(head)`).
///
/// Returns `None` (`0`) for generic/compound/interface/union/literal/alias types
/// so inline generic-arg dispatch never produces a false positive.
pub fn fast_type_canonical_id(ty: &RealizedTy<TypeHead>) -> Option<NonZeroU64> {
    match ty {
        RealizedTy::Null => NonZeroU64::new(TYPE_CANONICAL_ID_NULL),
        RealizedTy::Bool => NonZeroU64::new(TYPE_CANONICAL_ID_BOOL),
        RealizedTy::Int => NonZeroU64::new(TYPE_CANONICAL_ID_INT),
        RealizedTy::Float => NonZeroU64::new(TYPE_CANONICAL_ID_FLOAT),
        RealizedTy::String => NonZeroU64::new(TYPE_CANONICAL_ID_STRING),
        RealizedTy::Uint8Array => NonZeroU64::new(TYPE_CANONICAL_ID_UINT8ARRAY),
        RealizedTy::Bigint => NonZeroU64::new(TYPE_CANONICAL_ID_BIGINT),
        RealizedTy::Type => NonZeroU64::new(TYPE_CANONICAL_ID_TYPE),
        RealizedTy::Class(head, args) if args.is_empty() => {
            let raw = head.type_tag().raw();
            if raw >= TYPE_CANONICAL_ID_NOMINAL_MIN {
                NonZeroU64::new(raw)
            } else {
                None
            }
        }
        RealizedTy::Enum(head) => {
            let raw = head.type_tag().raw();
            if raw >= TYPE_CANONICAL_ID_NOMINAL_MIN {
                NonZeroU64::new(raw)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[derive(crate::Bake)]
#[bake(object_layout = Type)]
#[repr(C, align(16))]
pub struct TypeObject {
    pub(crate) header: ObjectHeader,
    pub canonical_id: Option<NonZeroU64>,
    pub ty: RealizedTy<TypeHead>,
}

impl TypeObject {
    pub fn new(canonical_id: Option<NonZeroU64>, ty: RealizedTy<TypeHead>) -> Self {
        let canonical_id = canonical_id.or_else(|| fast_type_canonical_id(&ty));
        Self {
            header: ObjectHeader::new(ObjectLayout::Type),
            canonical_id,
            ty,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_canonical_ids_cover_primitives_and_reject_compound() {
        assert_eq!(TYPE_OBJECT_CANONICAL_ID_OFFSET, 8);
        assert_eq!(
            TypeObject::new(None, RealizedTy::Null)
                .canonical_id
                .map(NonZeroU64::get),
            Some(TYPE_CANONICAL_ID_NULL)
        );
        assert_eq!(
            TypeObject::new(None, RealizedTy::Int)
                .canonical_id
                .map(NonZeroU64::get),
            Some(TYPE_CANONICAL_ID_INT)
        );
        assert_eq!(
            TypeObject::new(None, RealizedTy::String)
                .canonical_id
                .map(NonZeroU64::get),
            Some(TYPE_CANONICAL_ID_STRING)
        );
        assert_eq!(
            TypeObject::new(None, RealizedTy::list(RealizedTy::Int)).canonical_id,
            None
        );
        assert_eq!(
            TypeObject::new(None, RealizedTy::Unknown).canonical_id,
            None
        );
    }
}
