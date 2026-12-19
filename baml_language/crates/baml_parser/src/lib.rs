use baml_syntax::{
    complete::CompleteTree,
    nodes::{Arenas, FileTree},
};

pub mod error;
pub mod names;
pub use error::ParseError;
pub mod queries;
pub use queries::{TypedParse, parse_typed, tree_index, typed_parse_errors, typed_tree};

mod cursor;
mod expr;
mod function_union;
mod items;
mod lookahead;
mod parser;
mod patterns;
mod sink;
mod stmts;
mod templates;
mod types;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Parse {
    pub tree: FileTree,
    pub errors: Vec<ParseError>,
}

pub fn parse(text: &str) -> Parse {
    let input = cursor::Input::new(text);
    let mut arenas = Arenas::default();
    let mut errors = Vec::new();
    let root = {
        let out = sink::Sink::new(&mut arenas, &mut errors);
        let mut p = parser::Parser::new(cursor::Cursor::new(&input), out);
        items::source_file(&mut p)
    };
    let tree = FileTree::new(text.into(), input.into_tokens(), arenas, root);
    debug_assert!(
        !errors.is_empty() || CompleteTree::try_from(&tree).is_ok(),
        "a parse with no errors holds a `Missing` or a `Bogus`"
    );
    Parse { tree, errors }
}
