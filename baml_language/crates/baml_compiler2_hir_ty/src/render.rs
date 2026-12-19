use std::borrow::Cow;

use baml_base::{SourceFile, SourceRoot};
use baml_compiler2_hir::package::{ROOT_SEGMENT, edge_table};
use baml_type::{
    DeclName, Interface, LoweringTy, Name, Package, RESERVED_USER_PACKAGE, Ty, TyRenderStrategy,
    TypeName,
};

#[derive(Clone)]
pub struct Viewpoint<'a> {
    viewer: Option<SourceRoot>,
    namespace: Cow<'a, [Name]>,
    edges: &'a [(Name, SourceRoot)],
    db: &'a dyn baml_compiler2_hir::Db,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unspellable(pub DeclName);

struct NoEdge;

impl<'a> Viewpoint<'a> {
    pub fn user_facing(db: &'a dyn baml_compiler2_hir::Db, viewer: SourceRoot) -> Self {
        Self::for_namespace(db, viewer, Cow::Borrowed(&[]))
    }

    pub fn for_file(db: &'a dyn baml_compiler2_hir::Db, file: SourceFile) -> Self {
        let package = baml_compiler2_hir::file_package::file_package(db, file);
        Self::for_namespace(db, package.root, Cow::Owned(package.namespace_path))
    }

    pub fn for_namespace(
        db: &'a dyn baml_compiler2_hir::Db,
        viewer: SourceRoot,
        namespace: Cow<'a, [Name]>,
    ) -> Self {
        Self {
            viewer: Some(viewer),
            namespace,
            edges: edge_table(db, viewer),
            db,
        }
    }

    pub fn canonical(db: &'a dyn baml_compiler2_hir::Db) -> Self {
        Self {
            viewer: None,
            namespace: Cow::Borrowed(&[]),
            edges: &[],
            db,
        }
    }

    fn own_path(&self, decl: &DeclName) -> String {
        if decl.namespace() == self.namespace.as_ref() {
            decl.name().to_string()
        } else {
            join_path(Some(ROOT_SEGMENT), decl)
        }
    }

    fn edge_name(&self, root: SourceRoot) -> Option<&Name> {
        self.edges
            .iter()
            .find(|(_, target)| *target == root)
            .map(|(name, _)| name)
    }

    fn package_segment(&self, root: SourceRoot) -> Result<Option<Cow<'_, str>>, NoEdge> {
        if self.viewer == Some(root) {
            return Ok(None);
        }
        match (self.edge_name(root), self.viewer) {
            (Some(name), Some(_)) if self.edge_is_shadowed(name) => Err(NoEdge),
            (Some(name), _) => Ok(Some(Cow::Borrowed(name.as_str()))),
            (None, Some(_)) => Err(NoEdge),
            (None, None) => Ok(Some(self.display_package(root))),
        }
    }

    fn edge_is_shadowed(&self, name: &Name) -> bool {
        self.viewer.is_some_and(|viewer| {
            baml_compiler2_hir::namespace::namespace_declares(
                self.db,
                viewer,
                &self.namespace,
                name,
            )
        })
    }

    pub fn source_path(&self, decl: &DeclName) -> Result<String, Unspellable> {
        if let Some(keyword) = self.media_keyword(decl) {
            return Ok(keyword.to_string());
        }
        if self.viewer.is_none() {
            return Err(Unspellable(decl.clone()));
        }
        match self.package_segment(decl.root()) {
            Ok(None) => Ok(self.own_path(decl)),
            Ok(Some(package)) => Ok(join_path(Some(&package), decl)),
            Err(NoEdge) => self
                .reexport_path(decl)
                .ok_or_else(|| Unspellable(decl.clone())),
        }
    }

    fn reexport_path(&self, decl: &DeclName) -> Option<String> {
        self.edges.iter().find_map(|(edge, target)| {
            if self.edge_is_shadowed(edge) {
                return None;
            }
            let (namespace, name) =
                crate::package_interface::reexport_paths(self.db, *target).get(decl)?;
            Some(
                std::iter::once(edge.as_str())
                    .chain(namespace.iter().map(Name::as_str))
                    .chain(std::iter::once(name.as_str()))
                    .collect::<Vec<_>>()
                    .join("."),
            )
        })
    }

    pub fn display_package(&self, root: SourceRoot) -> Cow<'_, str> {
        if let Some(own) = root.self_name(self.db) {
            return Cow::Owned(own.to_string());
        }
        self.viewer
            .and_then(|viewer| baml_compiler2_hir::package::edge_path(self.db, viewer, root))
            .and_then(|hops| hops.last().map(|(_, edge, _)| Cow::Owned(edge.to_string())))
            .unwrap_or(Cow::Borrowed(RESERVED_USER_PACKAGE))
    }

    pub fn display_label(&self, root: SourceRoot) -> Name {
        Name::new(self.display_package(root).as_ref())
    }

    pub fn wire_head(&self, decl: &DeclName) -> TypeName {
        if self.viewer == Some(decl.root()) {
            TypeName::qualified(
                Package::Local,
                decl.namespace().clone(),
                decl.name().clone(),
            )
        } else {
            self.labelled_head(decl)
        }
    }

    pub fn labelled_head(&self, decl: &DeclName) -> TypeName {
        TypeName::qualified(
            Package::Dep(self.display_label(decl.root())),
            decl.namespace().clone(),
            decl.name().clone(),
        )
    }

    pub fn labelled_path(&self, decl: &DeclName) -> String {
        join_path(Some(&self.display_package(decl.root())), decl)
    }

    pub fn labelled_text(&self, ty: &Ty) -> String {
        ty.render_with(&Labelled(self))
    }

    pub fn source_text(&self, ty: &Ty) -> Result<String, Unspellable> {
        let strategy = SourceSpelling {
            viewpoint: self,
            unspellable: std::cell::Cell::new(None),
        };
        let text = ty.render_with(&strategy);
        match strategy.unspellable.into_inner() {
            Some(decl) => Err(Unspellable(decl)),
            None => Ok(text),
        }
    }

    pub fn package_prefix(&self, root: SourceRoot) -> Option<Cow<'_, str>> {
        match self.package_segment(root) {
            Ok(package) => package,
            Err(NoEdge) => Some(self.display_package(root)),
        }
    }

    pub fn path(&self, decl: &DeclName) -> String {
        if let Some(keyword) = self.media_keyword(decl) {
            return keyword.to_string();
        }
        match self.package_segment(decl.root()) {
            Ok(None) => self.own_path(decl),
            Ok(Some(package)) => join_path(Some(&package), decl),
            Err(NoEdge) => self
                .reexport_path(decl)
                .unwrap_or_else(|| join_path(Some(&self.display_package(decl.root())), decl)),
        }
    }
}

impl Viewpoint<'_> {
    fn media_keyword(&self, decl: &DeclName) -> Option<&'static str> {
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        let alias = baml_type::compiler_aliases::by_definition(lang, decl)?;
        matches!(
            alias.target,
            baml_type::compiler_aliases::AliasTarget::Media(_)
        )
        .then(|| alias.display_name())
    }
}

fn join_path(package: Option<&str>, decl: &DeclName) -> String {
    package
        .into_iter()
        .chain(decl.namespace().iter().map(Name::as_str))
        .chain(std::iter::once(decl.name().as_str()))
        .collect::<Vec<_>>()
        .join(".")
}

struct SourceSpelling<'v, 'a> {
    viewpoint: &'v Viewpoint<'a>,
    unspellable: std::cell::Cell<Option<DeclName>>,
}

impl TyRenderStrategy<DeclName> for SourceSpelling<'_, '_> {
    fn qtn(&self, qtn: &DeclName) -> String {
        match self.viewpoint.source_path(qtn) {
            Ok(path) => path,
            Err(Unspellable(decl)) => {
                let recorded = self.unspellable.take();
                self.unspellable.set(recorded.or(Some(decl)));
                self.viewpoint.path(qtn)
            }
        }
    }

    fn type_var(&self, name: &Name) -> String {
        self.viewpoint.type_var(name)
    }
}

struct Labelled<'v, 'a>(&'v Viewpoint<'a>);

impl TyRenderStrategy<DeclName> for Labelled<'_, '_> {
    fn qtn(&self, qtn: &DeclName) -> String {
        self.0.labelled_path(qtn)
    }

    fn type_var(&self, name: &Name) -> String {
        self.0.type_var(name)
    }
}

impl TyRenderStrategy<DeclName> for Viewpoint<'_> {
    fn qtn(&self, qtn: &DeclName) -> String {
        self.path(qtn)
    }

    fn type_var(&self, name: &Name) -> String {
        if self.viewer.is_some() && baml_type::is_synthetic_effect_param(name) {
            "callback".to_string()
        } else {
            name.to_string()
        }
    }
}

pub trait Spell {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String;
}

impl Spell for DeclName {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        viewpoint.path(self)
    }
}

impl Spell for Ty {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        self.render_with(viewpoint)
    }
}

impl Spell for LoweringTy {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        self.render_with(viewpoint)
    }
}

impl Spell for Interface {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        self.to_ty().render_with(viewpoint)
    }
}

impl<T: Spell> Spell for &T {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        (**self).spell(viewpoint)
    }
}

impl<T: Spell> Spell for Box<T> {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        (**self).spell(viewpoint)
    }
}
