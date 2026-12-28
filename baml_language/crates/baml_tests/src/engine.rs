//! Test database helpers shared by `baml_tests` integration tests.

use std::path::Path;

use baml_db::ProjectDatabase;
pub use baml_db::testing::TestDbExt;
pub use indexmap::IndexMap;

pub use crate::stdlib_prefix::OptLevel;

/// A fresh database with the stdlib installed and one `Workspace` root at
/// `root` (package `user`) — [`ProjectDatabase::new`] followed by
/// [`TestDbExt::workspace`].
pub fn db_with_root(root: &Path) -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db
}
