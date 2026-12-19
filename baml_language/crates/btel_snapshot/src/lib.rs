pub use bex_str::BexStr;

mod arena;
mod build;
pub mod context;
pub mod definition;
mod describe;
mod encoding;
mod graph;
mod hash;
pub mod host;
mod logical_bytes;
mod memory;
mod pool;
mod shape;
mod snapshot;
mod split;
mod tags;
mod walk;

pub use build::{Builder, Carried, Leaves, Reserved, forget_carried, string_map};
pub use definition::DefinitionRef;
pub use encoding::BlobScratch;
pub use graph::{
    BigintId, Description, FieldEntry, FunctionArgs, LabelId, Limit, MapEntry, MediaSource, NameId,
    ObjectId, OwnedType, Range, RedactionReason, SnapshotObject, SnapshotRoot, SnapshotValue,
    StringId, TypeId, TypeIdentity, Uint8ArrayData,
};
pub use hash::CasId;
pub use pool::{Limits, PoolConfig, PoolStats, SnapshotPool};
pub use shape::{BlobIndex, REFERENCE_WEIGHT, ShapePolicy, Shaper};
#[cfg(any(test, feature = "stats"))]
pub use snapshot::CaptureStats;
pub use snapshot::{Blob, Snapshot};
pub use split::{Kept, Leaf, Split, Structure};

#[cfg(test)]
mod decode_tests;
#[cfg(test)]
mod tests;
