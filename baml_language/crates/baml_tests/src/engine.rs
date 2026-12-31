use std::path::Path;

use baml_db::ProjectDatabase;
pub use baml_db::testing::TestDbExt;
pub use indexmap::IndexMap;

pub use crate::stdlib_prefix::OptLevel;

pub fn db_with_root(root: &Path) -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db
}
