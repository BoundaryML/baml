use crate::{Object, ThinPtr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TypeTag(u64);

impl TypeTag {
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

pub const TAG_NULL: TypeTag = TypeTag(0);
pub const TAG_BOOL: TypeTag = TypeTag(1);
pub const TAG_INT: TypeTag = TypeTag(2);
pub const TAG_FLOAT: TypeTag = TypeTag(3);
pub const TAG_OMITTED: TypeTag = TypeTag(4);
/// Truncated; this is some class instance but must be dereferenced for the full type tag
///
/// Has no meaning as a [`TypeTag`]; the slot is only reserved for use as a [`TruncatedTypeTag`]
pub const TAG_TRUNC_CLASS: TypeTag = TypeTag(5);
/// Truncated; this is some enum variant but must be dereferenced for the full type tag
///
/// Has no meaning as a [`TypeTag`]; the slot is only reserved for use as a [`TruncatedTypeTag`]
pub const TAG_TRUNC_ENUM: TypeTag = TypeTag(6);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TruncatedTypeTag(u32);

impl TruncatedTypeTag {
    pub const NULL: Self = Self::of_immediate(TAG_NULL);
    pub const BOOL: Self = Self::of_immediate(TAG_BOOL);
    pub const INT: Self = Self::of_immediate(TAG_INT);
    pub const FLOAT: Self = Self::of_immediate(TAG_FLOAT);
    pub const OMITTED: Self = Self::of_immediate(TAG_OMITTED);

    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Whether this tag identifies an immediate scalar rather than a heap object pointer.
    pub const fn is_immediate(self) -> bool {
        (self.0 as u64) <= TAG_OMITTED.0
    }

    /// Whether this tag identifies a heap object pointer rather than an immediate scalar.
    pub const fn is_object(self) -> bool {
        (self.0 as u64) > TAG_OMITTED.0
    }

    /// The tag of a value that holds no pointer, which is the same truncated
    /// or not.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "checked on the line before to be one of the five smallest tags"
    )]
    const fn of_immediate(tag: TypeTag) -> Self {
        assert!(tag.0 <= TAG_OMITTED.0);
        Self(tag.0 as u32)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TypeHead {
    pub type_tag: TypeTag,
    pub declaration: ThinPtr<Object>,
}

impl PartialEq for TypeHead {
    fn eq(&self, other: &Self) -> bool {
        self.type_tag == other.type_tag
    }
}
impl Eq for TypeHead {}

impl PartialOrd for TypeHead {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for TypeHead {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.type_tag.cmp(&other.type_tag)
    }
}
