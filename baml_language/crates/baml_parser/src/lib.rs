//! The BAML parser: a file's text to its typed [`baml_syntax`] tree.
//!
//! [`parse`] lexes, parses and returns the tree with every syntax error found.
//! The tree is complete for any input — a required position the text does not
//! fill is a `Missing`, tokens that fit no node are a `Bogus` — and both only
//! ever appear alongside an error in [`Parse::errors`].
//!
//! A compile reads a file through the Salsa queries in [`queries`]:
//! [`typed_tree`] and [`typed_parse_errors`] are cut off separately, so a
//! change that leaves the errors alone re-runs nothing that read only them;
//! [`tree_index`] adds the parent and owner links the IDE navigates with.
//!
//! Organization: `cursor` is the read head over the tokens, `sink` the arenas
//! and diagnostics being produced, `parser` the combinators that need both.
//! The grammar itself is free functions and `Parse` impls over `p` in
//! `items`, `types`, `expr`, `stmts`, `patterns` and `templates`, with the
//! pure lookaheads in `lookahead`; it cannot reach the cursor's position or
//! the sink's output except through their APIs.

use baml_base::expansion::Expansion;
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

/// A parsed file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Parse {
    pub tree: FileTree,
    pub errors: Vec<ParseError>,
}

/// Parse `text` completely.
pub fn parse(text: &str) -> Parse {
    parse_expanded(text, None)
}

/// Parse `text`, which was made as `expansion` says. The names that macros gave
/// to their variables are no errors.
pub fn parse_expanded(text: &str, expansion: Option<&Expansion>) -> Parse {
    let input = cursor::Input::new(text);
    let mut arenas = Arenas::default();
    let mut errors = Vec::new();
    let root = {
        let out = sink::Sink::new(&mut arenas, &mut errors);
        let mut p = parser::Parser::new(cursor::Cursor::new(&input), out, expansion);
        items::source_file(&mut p)
    };
    let tree = FileTree::new(text.into(), input.into_tokens(), arenas, root);
    debug_assert!(
        !errors.is_empty() || CompleteTree::try_from(&tree).is_ok(),
        "a parse with no errors holds a `Missing` or a `Bogus`"
    );
    Parse { tree, errors }
}
