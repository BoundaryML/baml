//! Where a declaration was written that macros changed.

use std::sync::Arc;

use baml_base::SourceFile;
use baml_syntax::{
    nodes::{
        AnyDoc, AssocTypeDecl, AssocTypeDef, ClassDef, EnumDef, EnumVariant, Field, FileTree,
        FunctionDef, GlobalItem, InterfaceDef, MethodSig, TestDef, TypeAliasDef,
    },
    tree::{AnyNode, AnyNodeId, List},
};
use text_size::{TextRange, TextSize};

/// The place of a declaration in [`SourceFile::written_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrittenDeclaration {
    /// With its docs and `#[...]`, if the range that was asked for has the docs.
    pub source: TextRange,
    /// Without them.
    pub own: TextRange,
}

/// Where the declaration at `range` of [`SourceFile::text`] was written. `None` when
/// no macro ran in the file, or when a macro added the declaration.
///
/// [`SourceFile::written_range`] cannot tell, since a macro can make any part of a
/// declaration new. The name of one that it only changed is the user's.
pub fn written_declaration(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
) -> Option<WrittenDeclaration> {
    let expansion = file.expansion(db).as_ref()?;
    let new = declaration_in(db, file, range)?;
    if expansion.is_made(new.name) {
        return None;
    }
    let name = expansion.written_range(TextRange::empty(new.name)).start();
    let written = declarations(&baml_parser::parse(&expansion.written).tree)
        .into_iter()
        .find(|one| one.name == name)?;
    let own = TextRange::new(written.own, written.range.end());
    let source = if range.start() < new.own {
        written.range
    } else {
        own
    };
    Some(WrittenDeclaration { source, own })
}

/// What to show as the source of the declaration at `range` of [`SourceFile::text`]:
/// a tree and the range in its text. This is what the user wrote, or the new code
/// when a macro added the declaration.
pub fn declaration_source(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
) -> (Arc<FileTree>, TextRange) {
    match written_declaration(db, file, range) {
        Some(written) => {
            let tree = baml_parser::parse(file.written_text(db)).tree;
            (Arc::new(tree), written.source)
        }
        None => (baml_parser::typed_tree(db, file), range),
    }
}

/// What to show as the place of the declaration at `range` of [`SourceFile::text`]:
/// where it was written, without its docs, or the `#[...]` that added it.
pub fn written_place(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
) -> TextRange {
    if file.expansion(db).is_none() {
        return range;
    }
    if let Some(written) = written_declaration(db, file, range) {
        return written.own;
    }
    // A macro can put a new name between parts of what it was given.
    let range = declaration_in(db, file, range).map_or(range, |one| TextRange::empty(one.name));
    file.written_range(db, range)
}

/// The declaration at `range` of [`SourceFile::text`].
fn declaration_in(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
) -> Option<Declaration> {
    // The names of its members come after its own.
    declarations(&baml_parser::typed_tree(db, file))
        .into_iter()
        .filter(|one| range.contains(one.name))
        .min_by_key(|one| one.name)
}

struct Declaration {
    range: TextRange,
    /// Where it starts after its docs. An `@attribute` belongs to it.
    own: TextSize,
    name: TextSize,
}

fn declarations(tree: &FileTree) -> Vec<Declaration> {
    let mut out = Vec::new();
    macro_rules! add {
        ($($kind:ident)*, |$node:ident| $name:expr) => {$(
            for id in tree.arenas().ids::<$kind>() {
                let $node = tree.get(id);
                out.extend(declaration(tree, AnyNodeId::of(id), $node.docs, $name));
            }
        )*};
    }
    add!(
        FunctionDef MethodSig ClassDef EnumDef InterfaceDef TypeAliasDef AssocTypeDecl AssocTypeDef,
        |node| node.name.ok().map(AnyNodeId::of)
    );
    add!(Field EnumVariant, |node| Some(AnyNodeId::of(node.name)));
    add!(GlobalItem, |node| tree
        .get(node.stmt)
        .pattern
        .ok()
        .and_then(|one| one.any_node_id()));
    add!(TestDef, |node| node
        .name
        .ok()
        .and_then(|one| one.any_node_id()));
    out
}

fn declaration(
    tree: &FileTree,
    node: AnyNodeId,
    docs: List<AnyDoc>,
    name: Option<AnyNodeId>,
) -> Option<Declaration> {
    let tokens = tree.tokens();
    let span = tree.arenas().span(node);
    let docs = tree.list(docs);
    let attribute = docs.iter().find(|doc| matches!(doc, AnyDoc::Attribute(_)));
    let own = match (attribute, docs.last()) {
        (Some(attribute), _) => tree.arenas().span(attribute.any_node_id()?).start(),
        (None, Some(last)) => {
            let after = tree.arenas().span(last.any_node_id()?).end();
            tokens
                .iter()
                .skip(after.index())
                .find(|token| !tokens.kind(*token).is_trivia())?
        }
        (None, None) => span.start(),
    };
    Some(Declaration {
        range: tokens.text_range(span),
        own: tokens.range(own).start(),
        name: tokens.text_range(tree.arenas().span(name?)).start(),
    })
}
