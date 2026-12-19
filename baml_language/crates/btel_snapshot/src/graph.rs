use std::{marker::PhantomData, sync::Arc};

use baml_type::{ConcreteMediaKind, DeclarationName, typetag::TypeTag};
use bex_str::BexStr;
use btel_types::DefinitionBlob;
use num_bigint::BigInt;

use crate::{arena::Arena, definition::DefinitionRef, hash};

macro_rules! index {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(transparent)]
        pub struct $name(pub u32);
    };
}
index!(ObjectId);
index!(StringId);
index!(LabelId);
index!(BigintId);
index!(TypeId);
index!(NameId);

#[repr(C)]
pub struct Range<T> {
    start: u32,
    len: u32,
    kind: PhantomData<fn() -> T>,
}
impl<T> Copy for Range<T> {}
impl<T> Clone for Range<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> std::fmt::Debug for Range<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Range")
            .field("start", &self.start)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}
impl<T> Range<T> {
    pub fn empty() -> Self {
        Self {
            start: 0,
            len: 0,
            kind: PhantomData,
        }
    }
    pub fn len(self) -> usize {
        self.len as usize
    }
    pub fn is_empty(self) -> bool {
        self.len == 0
    }
    pub(crate) fn new(start: usize, len: usize) -> Self {
        Self {
            start: u32::try_from(start).expect("arena exhausted"),
            len: u32::try_from(len).expect("arena exhausted"),
            kind: PhantomData,
        }
    }
    pub(crate) fn indexes(self) -> std::ops::Range<usize> {
        self.start as usize..self.start as usize + self.len as usize
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Uint8ArrayData {
    pub(crate) range: Range<u8>,
    pub(crate) digest: hash::Digest,
}
impl Uint8ArrayData {
    pub fn len(self) -> usize {
        self.range.len()
    }
    pub fn is_empty(self) -> bool {
        self.range.is_empty()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeIdentity {
    Resolved(baml_type::TaggedTypeName),
    Unresolved(TypeTag),
    Defined(DefinitionRef),
}
impl baml_type::HeadDisplay for TypeIdentity {
    fn head_display_name(&self) -> String {
        match self {
            Self::Resolved(head) => head.head_display_name(),
            Self::Unresolved(tag) => format!("<unresolved {tag:?}>"),
            Self::Defined(definition) => {
                format!("<definition {}.{}>", definition.group, definition.member)
            }
        }
    }
}
pub type OwnedType = baml_type::RecordedTy<TypeIdentity>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Values,
    Objects,
    Bytes,
    Depth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SnapshotValue {
    Null,
    OmittedArg,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(StringId),
    Bigint(BigintId),
    Object(ObjectId),
    Type(TypeId),
    Enum {
        declaration: ObjectId,
        variant: u32,
        name: LabelId,
    },
    Truncated(Limit),
    Redacted(RedactionReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedactionReason {
    Declared,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Description {
    Function,
    Closure,
    BoundMethod,
    GenericFunction,
    HostFunction,
    Future,
    UnscheduledFuture,
    Package,
    Interface,
    Implementation,
    TypeAlias,
    Sentinel,
}
#[derive(Debug)]
pub struct MapEntry {
    pub key: SnapshotValue,
    pub value: SnapshotValue,
}
#[derive(Debug)]
pub struct FieldEntry {
    pub key: BexStr,
    pub value: SnapshotValue,
}
#[derive(Debug)]
pub enum SnapshotObject {
    Uint8Array {
        data: Uint8ArrayData,
    },
    Uint8ArrayTruncated {
        original_len: usize,
    },
    List {
        element_type: TypeId,
        items: Range<SnapshotValue>,
        original_len: usize,
    },
    Tuple {
        element_types: Range<OwnedType>,
        items: Range<SnapshotValue>,
        original_len: usize,
    },
    Map {
        key_type: TypeId,
        value_type: TypeId,
        entries: Range<MapEntry>,
        original_len: usize,
    },
    Instance {
        type_arguments: Range<OwnedType>,
        declaration: ObjectId,
        fields: Range<FieldEntry>,
        original_len: usize,
    },
    Declaration {
        name: NameId,
        tag: TypeTag,
        is_enum: bool,
    },
    Cell(SnapshotValue),
    NonSnapshotableValue {},
    Descriptive {
        kind: Description,
        name: Option<LabelId>,
    },
    Media {
        kind: ConcreteMediaKind,
        mime_type: Option<LabelId>,
        source: MediaSource,
    },
    Truncated(Limit),
}
impl SnapshotObject {
    pub fn is_cut(&self) -> bool {
        match self {
            Self::Uint8ArrayTruncated { .. } | Self::Truncated(_) => true,
            Self::List {
                items,
                original_len,
                ..
            }
            | Self::Tuple {
                items,
                original_len,
                ..
            } => items.len() != *original_len,
            Self::Map {
                entries,
                original_len,
                ..
            } => entries.len() != *original_len,
            Self::Instance {
                fields,
                original_len,
                ..
            } => fields.len() != *original_len,
            Self::Uint8Array { .. }
            | Self::Declaration { .. }
            | Self::Cell(_)
            | Self::NonSnapshotableValue {}
            | Self::Descriptive { .. }
            | Self::Media { .. } => false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaSource {
    Url {
        url: LabelId,
        data: Option<StringId>,
    },
    File {
        path: LabelId,
        data: Option<StringId>,
    },
    Base64 {
        data: StringId,
    },
}
const _: () = assert!(std::mem::size_of::<SnapshotValue>() == 16);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<MapEntry>() == 32);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SnapshotObject>() == 32);

#[derive(Clone, Copy, Debug)]
pub struct FunctionArgs {
    pub parameter_count: usize,
    pub(crate) slots: Range<SnapshotValue>,
}
#[derive(Clone, Copy, Debug)]
pub enum SnapshotRoot {
    Value(SnapshotValue),
    FunctionArgs(FunctionArgs),
}
impl From<SnapshotValue> for SnapshotRoot {
    fn from(value: SnapshotValue) -> Self {
        Self::Value(value)
    }
}

#[derive(Debug)]
pub(crate) struct Bigint {
    pub(crate) value: Arc<BigInt>,
    pub(crate) digest: hash::Digest,
}
#[derive(Debug)]
pub(crate) struct Type {
    pub(crate) ty: OwnedType,
    pub(crate) leaf: hash::TypeLeaf,
    pub(crate) defined: bool,
}

#[derive(Debug)]
pub(crate) struct Declared {
    pub(crate) name: DeclarationName,
    pub(crate) definition: Option<DefinitionRef>,
}

#[derive(Default)]
pub(crate) struct Graph {
    pub(crate) objects: Arena<SnapshotObject>,
    pub(crate) values: Arena<SnapshotValue>,
    pub(crate) entries: Arena<MapEntry>,
    pub(crate) fields: Arena<FieldEntry>,
    pub(crate) bytes: Arena<u8>,
    pub(crate) strings: Arena<BexStr>,
    pub(crate) labels: Arena<BexStr>,
    pub(crate) bigints: Arena<Bigint>,
    pub(crate) types: Arena<Type>,
    pub(crate) names: Arena<Declared>,
    pub(crate) definitions: Arena<Arc<DefinitionBlob>>,
}
impl Graph {
    pub(crate) fn clear(&mut self) {
        let Self {
            objects,
            values,
            entries,
            fields,
            bytes,
            strings,
            labels,
            bigints,
            types,
            names,
            definitions,
        } = self;
        objects.clear();
        values.clear();
        entries.clear();
        fields.clear();
        bytes.clear();
        strings.clear();
        labels.clear();
        bigints.clear();
        types.clear();
        names.clear();
        definitions.clear();
    }
    pub(crate) fn capacity_bytes(&self) -> usize {
        let Self {
            objects,
            values,
            entries,
            fields,
            bytes,
            strings,
            labels,
            bigints,
            types,
            names,
            definitions,
        } = self;
        [
            objects.capacity_bytes(),
            values.capacity_bytes(),
            entries.capacity_bytes(),
            fields.capacity_bytes(),
            bytes.capacity_bytes(),
            strings.capacity_bytes(),
            labels.capacity_bytes(),
            bigints.capacity_bytes(),
            types.capacity_bytes(),
            names.capacity_bytes(),
            definitions.capacity_bytes(),
        ]
        .into_iter()
        .fold(0, usize::saturating_add)
    }
}
