use std::sync::Arc;

use baml_base::SourceFile;
use baml_syntax::{index::TreeIndex, nodes::FileTree};

use crate::{ParseError, parse};

#[salsa::tracked]
pub struct TypedParse<'db> {
    #[tracked]
    #[returns(clone)]
    pub tree: Arc<FileTree>,

    #[tracked]
    #[returns(clone)]
    pub errors: Arc<[ParseError]>,
}

#[salsa::tracked(returns(clone))]
pub fn parse_typed(db: &dyn salsa::Database, file: SourceFile) -> TypedParse<'_> {
    let parsed = parse(file.text(db));
    TypedParse::new(db, Arc::new(parsed.tree), parsed.errors.into())
}

pub fn typed_tree(db: &dyn salsa::Database, file: SourceFile) -> Arc<FileTree> {
    parse_typed(db, file).tree(db)
}

pub fn typed_parse_errors(db: &dyn salsa::Database, file: SourceFile) -> Arc<[ParseError]> {
    parse_typed(db, file).errors(db)
}

#[salsa::tracked(returns(clone))]
pub fn tree_index(db: &dyn salsa::Database, file: SourceFile) -> Arc<TreeIndex> {
    Arc::new(TreeIndex::build(&typed_tree(db, file)))
}
