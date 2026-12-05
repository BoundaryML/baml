use crate::{Object, ThinPtr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TypeTag(u64);

impl TypeTag {
    pub const fn raw(self) -> u64 {
        self.0
    }

    pub const fn from_raw(v: u64) -> Self {
        Self(v)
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

/// Dense `u32` tag constants for Cranelift codegen and the native runtime.
///
/// Values `0..=4` are immediate scalars whose payload is inline data.
/// Values `>= FIRST_HEAP_TAG` identify heap object layouts.
pub mod tag {
    // Immediates (0..=4)
    pub const NULL: u32 = 0;
    pub const BOOL: u32 = 1;
    pub const INT: u32 = 2;
    pub const FLOAT: u32 = 3;
    pub const OMITTED: u32 = 4;

    /// First heap-allocated object tag.
    pub const FIRST_HEAP_TAG: u32 = 5;

    // Heap object tags (matching `TAG_TRUNC_CLASS` / `TAG_TRUNC_ENUM` and every `ObjectLayout`)
    pub const INSTANCE: u32 = 5;
    pub const ENUM_VARIANT: u32 = 6;
    pub const STRING: u32 = 7;
    pub const SMOL_STRING: u32 = 8;
    pub const STRING_SLICE: u32 = 9;
    pub const CLASS: u32 = 10;
    pub const ENUM: u32 = 11;
    pub const INTERFACE: u32 = 12;
    pub const PACKAGE: u32 = 13;
    pub const ARRAY: u32 = 14;
    pub const ARRAY_STORAGE: u32 = 15;
    pub const MAP: u32 = 16;
    pub const MAP_ENTRIES: u32 = 17;
    pub const MAP_INDEX: u32 = 18;
    pub const CELL: u32 = 19;
    pub const FUTURE: u32 = 20;
    pub const CLOSURE: u32 = 21;
    pub const BOUND_METHOD: u32 = 22;
    pub const RAW_FUNCTION: u32 = 23;
    pub const REALIZED_FUNCTION: u32 = 24;
    pub const HOST_CLOSURE: u32 = 25;
    pub const BIGINT: u32 = 26;
    pub const BYTES: u32 = 27;
    pub const TUPLE: u32 = 28;
    pub const TYPE: u32 = 29;
    pub const RUST_INSTANCE: u32 = 30;
    pub const IMPL_RULE: u32 = 31;
    pub const IMPL_RULE_TABLE: u32 = 32;

    /// Exclusive upper bound on valid tag IDs.
    pub const TAGS_END: u32 = 33;

    /// Returns `true` if `id` identifies a heap object pointer rather than an immediate.
    #[inline]
    pub const fn is_heap_tag(id: u32) -> bool {
        id >= FIRST_HEAP_TAG && id < TAGS_END
    }

    /// Returns `true` if `id` is `STRING`, `SMOL_STRING`, or `STRING_SLICE`.
    #[inline]
    pub const fn is_string_tag(id: u32) -> bool {
        matches!(id, STRING | SMOL_STRING | STRING_SLICE)
    }

    /// Returns `true` if `id` is a callable object tag.
    #[inline]
    pub const fn is_callable_tag(id: u32) -> bool {
        matches!(
            id,
            CLOSURE | BOUND_METHOD | RAW_FUNCTION | REALIZED_FUNCTION | HOST_CLOSURE
        )
    }
}

pub use tag::{is_callable_tag, is_heap_tag, is_string_tag};

const _: () = assert!(tag::INSTANCE as u64 == TAG_TRUNC_CLASS.0);
const _: () = assert!(tag::ENUM_VARIANT as u64 == TAG_TRUNC_ENUM.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TruncatedTypeTag(u32);

impl TruncatedTypeTag {
    pub const NULL: Self = Self::of_immediate(TAG_NULL);
    pub const BOOL: Self = Self::of_immediate(TAG_BOOL);
    pub const INT: Self = Self::of_immediate(TAG_INT);
    pub const FLOAT: Self = Self::of_immediate(TAG_FLOAT);
    pub const OMITTED: Self = Self::of_immediate(TAG_OMITTED);

    pub const INSTANCE: Self = Self(tag::INSTANCE);
    pub const ENUM_VARIANT: Self = Self(tag::ENUM_VARIANT);
    pub const STRING: Self = Self(tag::STRING);
    pub const SMOL_STRING: Self = Self(tag::SMOL_STRING);
    pub const STRING_SLICE: Self = Self(tag::STRING_SLICE);
    pub const CLASS: Self = Self(tag::CLASS);
    pub const ENUM: Self = Self(tag::ENUM);
    pub const INTERFACE: Self = Self(tag::INTERFACE);
    pub const PACKAGE: Self = Self(tag::PACKAGE);
    pub const ARRAY: Self = Self(tag::ARRAY);
    pub const ARRAY_STORAGE: Self = Self(tag::ARRAY_STORAGE);
    pub const MAP: Self = Self(tag::MAP);
    pub const MAP_ENTRIES: Self = Self(tag::MAP_ENTRIES);
    pub const MAP_INDEX: Self = Self(tag::MAP_INDEX);
    pub const CELL: Self = Self(tag::CELL);
    pub const FUTURE: Self = Self(tag::FUTURE);
    pub const CLOSURE: Self = Self(tag::CLOSURE);
    pub const BOUND_METHOD: Self = Self(tag::BOUND_METHOD);
    pub const RAW_FUNCTION: Self = Self(tag::RAW_FUNCTION);
    pub const REALIZED_FUNCTION: Self = Self(tag::REALIZED_FUNCTION);
    pub const HOST_CLOSURE: Self = Self(tag::HOST_CLOSURE);
    pub const BIGINT: Self = Self(tag::BIGINT);
    pub const BYTES: Self = Self(tag::BYTES);
    pub const TUPLE: Self = Self(tag::TUPLE);
    pub const TYPE: Self = Self(tag::TYPE);
    pub const RUST_INSTANCE: Self = Self(tag::RUST_INSTANCE);
    pub const IMPL_RULE: Self = Self(tag::IMPL_RULE);
    pub const IMPL_RULE_TABLE: Self = Self(tag::IMPL_RULE_TABLE);

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub const fn from_raw(v: u32) -> Self {
        Self(v)
    }

    pub const fn is_heap(self) -> bool {
        tag::is_heap_tag(self.0)
    }

    pub const fn is_string(self) -> bool {
        tag::is_string_tag(self.0)
    }

    pub const fn is_callable(self) -> bool {
        tag::is_callable_tag(self.0)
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
