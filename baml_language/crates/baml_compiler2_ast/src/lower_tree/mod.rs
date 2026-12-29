//! Lowering from the typed syntax tree (`baml_syntax`) to the AST arenas
//! (`ExprBody`, `TypeExpr`), read off typed fields. The arenas and the
//! desugaring helpers live in `lower_expr_body` and `lower_type_expr`.
//!
//! Spans are the node's own: a node's span never includes trivia, a postfix
//! modifier spans the type it modifies plus itself.

use baml_base::Name;
use baml_syntax::{
    nodes::{self, FileTree},
    token::TokenIdx,
    tree::{AnyNode, AnyNodeId, Id, Missing, NodeKindOf},
};
use text_size::TextRange;

pub mod body;
pub mod items;
pub mod templates;
pub mod types;

pub use body::lower_body;
pub use items::{TestDecl, lower_file, lower_file_with_stdlib, test_decls};

/// A read-only view of the tree being lowered: the lookups every lowering
/// function needs, named for what they return.
#[derive(Clone, Copy)]
pub struct View<'t> {
    pub tree: &'t FileTree,
}

impl<'t> View<'t> {
    pub fn new(tree: &'t FileTree) -> Self {
        Self { tree }
    }

    pub(crate) fn node<T: NodeKindOf>(self, id: Id<T>) -> &'t T
    where
        nodes::Arenas: baml_syntax::tree::HasArena<T>,
    {
        self.tree.get(id)
    }

    /// The text of a node: its tokens from first to last, trivia inside
    /// included, none outside.
    pub(crate) fn range(self, id: AnyNodeId) -> TextRange {
        self.tree.tokens().text_range(self.tree.arenas().span(id))
    }

    pub(crate) fn range_of<T: NodeKindOf>(self, id: Id<T>) -> TextRange {
        self.range(AnyNodeId::of(id))
    }

    /// The range of a union value; a union's every alternative is a node.
    pub(crate) fn range_any(self, node: &impl AnyNode) -> TextRange {
        self.range(
            node.any_node_id()
                .unwrap_or_else(|| unreachable!("every alternative of the union is a node")),
        )
    }

    pub(crate) fn token_range(self, token: TokenIdx) -> TextRange {
        self.tree.tokens().range(token)
    }

    pub(crate) fn text(self, token: TokenIdx) -> &'t str {
        self.tree.token_text(token)
    }

    /// The source text a node covers.
    pub(crate) fn text_of(self, id: AnyNodeId) -> &'t str {
        &self.tree.text()[self.range(id)]
    }

    pub(crate) fn name(self, id: Id<nodes::Name>) -> Name {
        Name::new(self.text(self.node(id).token.idx))
    }

    pub(crate) fn name_range(self, id: Id<nodes::Name>) -> TextRange {
        self.token_range(self.node(id).token.idx)
    }

    /// Where something that is not there would have been.
    pub(crate) fn missing_range(missing: Missing) -> TextRange {
        TextRange::empty(missing.at())
    }

    pub(crate) fn pass_mode(
        self,
        token: Option<baml_syntax::token::Token<baml_syntax::token::sets::PassModeKw>>,
    ) -> baml_base::PassMode {
        match token.map(|t| self.tree.tokens().kind(t.idx)) {
            Some(baml_syntax::token::TokenKind::Mut) => baml_base::PassMode::Mut,
            Some(baml_syntax::token::TokenKind::Move) => baml_base::PassMode::Move,
            _ => baml_base::PassMode::Read,
        }
    }
}
