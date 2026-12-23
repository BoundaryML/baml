//! Test impact analysis: which tests a change can affect.
//!
//! [`ImpactGraph::build`] analyzes one revision of a package and
//! [`ImpactGraph::snapshot`] records, for every test and global initializer, a
//! fingerprint of everything it can reach. [`select()`] compares a base and a
//! head snapshot and returns the head tests whose behavior the change can
//! affect.
//!
//! The analysis over-approximates: a selected test may turn out to be
//! unaffected, but a test that is not selected cannot observe the change.
//! Whatever the analysis cannot vouch for (a syntax error, a dependency
//! package, a different toolchain) selects every test.

mod analyze;
pub mod select;
pub mod snapshot;

pub use analyze::{
    EXTERNAL_FS, EXTERNAL_LOCK, EXTERNAL_NET, EXTERNAL_PROCESS, EXTERNAL_STATE, EdgeKind,
    ImpactGraph, PackageNode, PackageRustImpact, RustImpact, StaticTestFacts, WorkspaceImpactGraph,
    is_external_state,
};
pub use select::{
    Assumptions, CAPTURED_LOCAL_PREFIX, OrderedRoot, Reason, RunFilter, SelectedTests, Selection,
    USES_OTHER_PACKAGES, select,
};
pub use snapshot::{Fingerprint, ImpactSnapshot, RootKind, RootSnapshot, UNKNOWN_EFFECTS};
