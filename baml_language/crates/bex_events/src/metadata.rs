pub use btel_types::{
    DefinitionKey, FunctionMetadata, FunctionMetadataTable, RuntimeFunctionKind,
    RuntimeFunctionOrigin, SourceSpan,
};

use crate::ids::{ProgramId, SourceSnapshotId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramMetadata {
    pub program_id: ProgramId,
    pub source_snapshot_id: Option<SourceSnapshotId>,
    pub function_table: FunctionMetadataTable,
}
