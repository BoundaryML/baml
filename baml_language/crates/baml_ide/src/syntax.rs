use std::sync::Arc;

use baml_base::SourceFile;
use baml_compiler2_hir::contributions::Definition;
use baml_syntax::{
    index::TreeIndex,
    nodes::FileTree,
    token::{Ident, TokenAtOffset, TokenIdx, TokenKind, TokenSet as _},
    tree::AnyNodeId,
};
use text_size::{TextRange, TextSize};

#[derive(Clone)]
pub struct TokenRef {
    tree: Arc<FileTree>,
    idx: TokenIdx,
}

impl TokenRef {
    pub fn tree(&self) -> &FileTree {
        &self.tree
    }

    pub fn idx(&self) -> TokenIdx {
        self.idx
    }

    pub fn kind(&self) -> TokenKind {
        self.tree.tokens().kind(self.idx)
    }

    pub fn text(&self) -> &str {
        self.tree.token_text(self.idx)
    }

    pub fn range(&self) -> TextRange {
        self.tree.tokens().range(self.idx)
    }

    pub fn is_ident(&self) -> bool {
        Ident::KINDS.contains(self.kind())
    }

    pub fn prev(&self) -> Option<Self> {
        let idx = TokenIdx(self.idx.0.checked_sub(1)?);
        Some(Self {
            tree: Arc::clone(&self.tree),
            idx,
        })
    }

    pub fn prev_significant(&self) -> Option<Self> {
        let idx = self.tree.tokens().prev_significant(self.idx)?;
        Some(Self {
            tree: Arc::clone(&self.tree),
            idx,
        })
    }

    pub fn owner(&self, index: &TreeIndex) -> Option<AnyNodeId> {
        debug_assert!(index.is_for(&self.tree));
        index.token_owner(self.idx)
    }
}

pub fn find_token_at_offset(
    db: &dyn salsa::Database,
    file: SourceFile,
    offset: TextSize,
) -> Option<TokenRef> {
    let tree = baml_parser::typed_tree(db, file);
    let idx = match tree.tokens().token_at_offset(offset) {
        TokenAtOffset::Single(idx) => idx,
        TokenAtOffset::Between { left, right } => {
            if tree.tokens().kind(right).is_trivia() {
                left
            } else {
                right
            }
        }
        TokenAtOffset::None => return None,
    };
    Some(TokenRef { tree, idx })
}

pub(crate) fn definition_span<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    def: Definition<'db>,
) -> Option<(SourceFile, TextRange)> {
    let def_file = def.file(db);
    let contributions = baml_compiler2_hir::file_symbol_contributions(db, def_file);

    let name_span = contributions
        .types
        .iter()
        .find_map(|(_, contrib)| (contrib.definition == def).then_some(contrib.name_span))
        .or_else(|| {
            contributions
                .values
                .iter()
                .find_map(|(_, contrib)| (contrib.definition == def).then_some(contrib.name_span))
        })?;

    Some((def_file, name_span))
}

pub(crate) fn dotted_chain_to(token: &TokenRef) -> Vec<baml_base::Name> {
    let mut chain = vec![baml_base::Name::new(token.text())];
    let mut cursor = token.clone();
    while let Some(dot) = cursor.prev_significant()
        && dot.kind() == TokenKind::Dot
        && let Some(word) = dot.prev_significant()
        && word.is_ident()
    {
        chain.push(baml_base::Name::new(word.text()));
        cursor = word;
    }
    chain.reverse();
    chain
}

pub(crate) fn extract_pat_from_stmt(
    expr_body: &baml_compiler2_ast::ExprBody,
    stmt_id: baml_compiler2_ast::StmtId,
) -> Option<baml_compiler2_ast::PatId> {
    let stmt = expr_body
        .stmts
        .iter()
        .find_map(|(id, stmt)| (id == stmt_id).then_some(stmt))?;

    match stmt {
        baml_compiler2_ast::Stmt::Let { pattern, .. }
        | baml_compiler2_ast::Stmt::For {
            binding: pattern, ..
        } => Some(*pattern),
        _ => None,
    }
}
