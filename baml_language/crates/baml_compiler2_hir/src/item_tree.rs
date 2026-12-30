//! Where each item of a file is declared.
//!
//! The declarations themselves stay in [`file_ast`](crate::file_ast); the
//! [`ItemTree`] maps an item's stable `*Loc` to its place there, together with
//! what the AST does not say outright: who owns it, its methods as `Loc`s, and
//! the scope it opened.
//!
//! Private to this crate: it lives in the `no_eq` semantic index, so consumers
//! read items through the [`item_data`](crate::item_data) firewall queries.

use baml_base::Name;
use baml_compiler2_ast::{self as ast, Item};
use indexmap::IndexMap;
use rustc_hash::FxBuildHasher;

use crate::{
    Db,
    item_data::ScopeOwner,
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::FileScopeId,
};

/// Every item of a file, methods included, in the order the builder met them.
pub(crate) type ItemTree<'db> = IndexMap<ScopeOwner<'db>, ItemEntry<'db>, FxBuildHasher>;

pub(crate) struct ItemEntry<'db> {
    pub source: ItemSource,
    /// The item it is written in: a method's class, interface or `implements`
    /// block; an in-body `implements` block's class. By identity rather than
    /// by name, so two classes of one name keep their own blocks.
    pub owner: Option<ScopeOwner<'db>>,
    /// The methods a class, interface or `implements` block declares; an
    /// interface's defaults come before its required ones. A method in a
    /// class's `implements` block is the block's, not the class's.
    pub methods: Vec<FunctionLoc<'db>>,
    /// `None` for a required interface method: it has no body to scope.
    pub scope: Option<FileScopeId>,
}

pub(crate) enum ItemSource {
    /// An index into [`FileAst::items`](crate::FileAst::items).
    Item(usize),
    /// A method with a body: the item it is declared in, and its index there.
    Method(usize, usize),
    /// A required interface method. The AST holds it as a bare signature; here
    /// it is a function like any other, whose `body` is `None`.
    Required(Box<ast::FunctionDef>),
}

/// The function item a required interface method stands for.
pub(crate) fn required_method(sig: &ast::MethodSigDef) -> ast::FunctionDef {
    // A default written on a signature is reported at lowering, not kept.
    let params = sig.params.iter().cloned();
    ast::FunctionDef {
        name: sig.name.clone(),
        generic_params: sig.generic_params.clone(),
        params: params
            .map(|param| ast::Param {
                default: None,
                ..param
            })
            .collect(),
        defaults: ast::FunctionDefaults::empty(),
        return_type: sig.return_type.clone(),
        throws: sig.throws.clone(),
        body: None,
        attributes: Vec::new(),
        tag_exprs: ast::TagExprs::empty(),
        metadata: ast::FunctionMetadata {
            origin: ast::FunctionOrigin::UserDefined,
            is_language_internal: false,
            trace_passthrough: false,
            explicit_trace_passthrough: false,
        },
        docstring: sig.docstring.clone(),
        is_inline: sig.is_inline,
        is_tagged_template_tag: false,
        trust_me_bro: None,
        directives: ast::RustDirectives::NONE,
        rust_crate: None,
        rust_crate_span: None,
        trace_hook: None,
        span: sig.span,
        name_span: sig.name_span,
    }
}

impl<'db> ScopeOwner<'db> {
    pub(crate) fn entry(self, db: &'db dyn Db) -> &'db ItemEntry<'db> {
        &crate::file_semantic_index(db, self.file(db)).item_tree[&self]
    }

    /// The top-level AST item this one is, or is a method of.
    fn ast_item(self, db: &'db dyn Db) -> &'db Item {
        match self.entry(db).source {
            ItemSource::Item(item) | ItemSource::Method(item, _) => {
                &crate::file_ast(db, self.file(db)).items[item]
            }
            ItemSource::Required(_) => unreachable!("a required method is its own definition"),
        }
    }
}

impl<'db> FunctionLoc<'db> {
    pub(crate) fn def(self, db: &'db dyn Db) -> &'db ast::FunctionDef {
        let loc = ScopeOwner::Function(self);
        match &loc.entry(db).source {
            ItemSource::Required(def) => def,
            ItemSource::Item(_) => match loc.ast_item(db) {
                Item::Function(def) => def,
                _ => unreachable!(),
            },
            ItemSource::Method(_, method) => match loc.ast_item(db) {
                Item::Class(class) => &class.methods[*method],
                Item::Interface(interface) => &interface.default_methods[*method],
                Item::ImplementsFor(block) => &block.methods[*method],
                _ => unreachable!(),
            },
        }
    }
}

macro_rules! ast_definitions {
    ($($loc:ident($item:ident) -> $def:ident,)*) => {$(
        impl<'db> $loc<'db> {
            pub(crate) fn def(self, db: &'db dyn Db) -> &'db ast::$def {
                match ScopeOwner::from(self).ast_item(db) {
                    Item::$item(def) => def,
                    _ => unreachable!(),
                }
            }
        }
    )*};
}

ast_definitions! {
    ClassLoc(Class) -> ClassDef,
    EnumLoc(Enum) -> EnumDef,
    InterfaceLoc(Interface) -> InterfaceDef,
    TypeAliasLoc(TypeAlias) -> TypeAliasDef,
    LetLoc(Let) -> LetDef,
    ImplLoc(ImplementsFor) -> ImplementsForDef,
}

/// The head name used to seed an impl's stable id from a target `TypeExpr`:
/// the last path segment, or a coarse tag for a non-path target. It only needs
/// to be position-independent and reasonably distributed; the `LocalItemId`
/// collision index tells apart impls that share both heads.
pub(crate) fn impl_head_name(te: &ast::TypeExpr) -> Name {
    match &te.kind {
        ast::TypeExprKind::Path { path, .. } => {
            path.last().cloned().unwrap_or_else(|| Name::new("#path"))
        }
        _ => Name::new("#nonpath"),
    }
}
