mod doc;
mod printer;

#[cfg(test)]
mod tests;

pub(crate) use doc::display_width;
pub use doc::{Doc, Docs, GroupId, Measure, SuffixWidth, Variant, VerbatimPiece};
