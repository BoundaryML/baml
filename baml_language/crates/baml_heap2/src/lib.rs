//! Runtime heap allocation and static program metadata materialization on top
//! of [`baml_heap2_types`].

mod arena_builder;
mod static_materialize;

pub use arena_builder::{PackageArenaBuilder, PackageArenaSizer};
pub use static_materialize::{MaterializedProgram, materialize_static_metadata};
