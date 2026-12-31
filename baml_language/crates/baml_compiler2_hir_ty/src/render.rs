//! Spelling compile-time types from a viewpoint.
//!
//! A compile-time head ([`DeclName`]) carries the declaring root, not a name,
//! so nothing renders it without a viewpoint: which root is looking, and the
//! names it reaches other roots by. This module is the one place that
//! decision is made for the type checker's own output — diagnostics and
//! canonical dumps. Every other renderer of compile-time types (the IDE's
//! hover, describe) implements [`TyRenderStrategy`] with its own policy.
//!
//! A package has no intrinsic name (`TYPE_SYSTEM.md` § Declarations,
//! Packages, and Names). The one label a package is ever SHOWN by outside
//! a viewer's edges is [`Viewpoint::display_package`]: its declared name,
//! else the name its nearest dependent reaches it by, else the stand-in
//! [`RESERVED_USER_PACKAGE`]. Nothing reads a label back into a package.

use std::{borrow::Cow, cell::Cell};

use baml_base::{SourceFile, SourceRoot};
use baml_compiler2_hir::package::{ROOT_SEGMENT, edge_table};
use baml_type::{
    DeclName, Interface, Name, Package, RESERVED_USER_PACKAGE, Ty, TyRenderStrategy, TypeName,
    interned::SpelledTy,
};

/// A viewpoint: the root looking (when there is one), the namespace in it
/// that is looking, and the names it reaches its dependencies by.
///
/// Rendering *user-facing* (a viewer is set) spells a declaration as source
/// in the viewer's namespace writes it (`TYPE_SYSTEM.md` § Declarations,
/// Packages, and Names): a declaration of that namespace bare, any other
/// declaration of the viewer's package `root.`-qualified, every dependency
/// by the viewer's edge name for it, a declaration a dependency re-exports
/// by the path the re-export gives it — and a package the viewer has no
/// edge to by its display label ([`display_package`](Self::display_package));
/// synthetic effect parameters show as `callback`. Rendering *canonically*
/// (no viewer) spells every package by its display label and every parameter
/// verbatim, which is what dumps and identity-bearing text expect.
#[derive(Clone)]
pub struct Viewpoint<'a> {
    viewer: Option<SourceRoot>,
    namespace: Cow<'a, [Name]>,
    edges: &'a [(Name, SourceRoot)],
    db: &'a dyn baml_compiler2_hir::Db,
}

impl<'a> Viewpoint<'a> {
    pub fn user_facing(db: &'a dyn baml_compiler2_hir::Db, viewer: SourceRoot) -> Self {
        Self::for_namespace(db, viewer, Cow::Borrowed(&[]))
    }

    pub fn for_file(db: &'a dyn baml_compiler2_hir::Db, file: SourceFile) -> Self {
        let package = baml_compiler2_hir::file_package::file_package(db, file);
        Self::for_namespace(db, package.root, Cow::Owned(package.namespace_path))
    }

    fn for_namespace(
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

    /// The name source in the viewing namespace reaches `root` by: the
    /// viewer's edge name for it, unless an item of the namespace shadows
    /// that name.
    fn edge_name(&self, root: SourceRoot) -> Option<&Name> {
        self.edges
            .iter()
            .find(|(_, target)| *target == root)
            .map(|(name, _)| name)
            .filter(|name| !self.edge_is_shadowed(name))
    }

    /// Whether an item of the viewing namespace is spelled like the viewer's
    /// edge `name`: source there reads the name as the item, so the edge is
    /// out of reach — for the package it leads to and for everything that
    /// package re-exports alike (`TYPE_SYSTEM.md` § Declarations, Packages,
    /// and Names).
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

    /// The dotted path of `decl` as source in the viewer's namespace writes
    /// it: bare for a declaration of that namespace, `root.ns.Name` for the
    /// rest of the viewer's package, `edge.ns.Name` for a dependency,
    /// `edge.ns.Name` by the re-export's path for a declaration a dependency
    /// re-exports. `None` when the viewer reaches the declaration no such way
    /// (a transitive dependency's type reaching the viewer through a
    /// signature, a foreign package behind a mount) — and for every
    /// declaration when no viewer is looking: a canonical rendering is for
    /// display, and nothing writes it as source.
    pub fn source_path(&self, decl: &DeclName) -> Option<String> {
        if let Some(keyword) = self.builtin_class_keyword(decl) {
            return Some(keyword.to_string());
        }
        if self.viewer == Some(decl.root()) {
            return Some(if decl.namespace() == self.namespace.as_ref() {
                decl.name().to_string()
            } else {
                join_path(ROOT_SEGMENT, decl.namespace(), decl.name())
            });
        }
        if let Some(edge) = self.edge_name(decl.root()) {
            return Some(join_path(edge.as_str(), decl.namespace(), decl.name()));
        }
        self.reexport_path(decl)
    }

    fn reexport_path(&self, decl: &DeclName) -> Option<String> {
        self.edges.iter().find_map(|(edge, target)| {
            if self.edge_is_shadowed(edge) {
                return None;
            }
            let (namespace, name) =
                crate::package_interface::reexport_paths(self.db, *target).get(decl)?;
            Some(join_path(edge.as_str(), namespace, name))
        })
    }

    /// A package's display label from this viewpoint — how a package the
    /// viewer has no edge to is shown, display only, never source
    /// ([`source_path`](Self::source_path) refuses it) — following Rust,
    /// which prints such a crate's own name: the package's declared name
    /// when it has one; an unnamed package shows the name its nearest
    /// dependent reaches it by (the last hop of the shortest edge path from
    /// the viewer), the one spelling some manifest actually wrote. Once
    /// workspace and external packages are distinguished, a workspace
    /// package's name is to win over an external one's. With no edge path at
    /// all — an unnamed package from no viewer, the primary package of a
    /// project with no manifest — the stand-in [`RESERVED_USER_PACKAGE`].
    ///
    /// The ONE label rule: the executable's package labels, canonical dumps,
    /// and the SDK boundary's symbol names all read it. A label is neither
    /// unique nor identifying, and nothing reads one back into a package.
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

    /// A compile-time head packed into a wire name for display: the viewer's
    /// own package as `Local`, every other package as a dependency under its
    /// [`display_package`](Self::display_package) label, then its path. A
    /// display vehicle for printers that take a [`TypeName`] (operand
    /// metadata, MIR dumps, the SDK symbol pool) — never an identity, and
    /// nothing resolves a declaration from it. With no viewer every package
    /// is a dependency: canonical spells every package.
    pub fn wire_head(&self, decl: &DeclName) -> TypeName {
        // `Local` is the viewer's own package and nothing else: a package
        // that merely LABELS as the stand-in `user` is a dependency on the
        // wire, so the label is never read back as locality.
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
        join_path(
            &self.display_package(decl.root()),
            decl.namespace(),
            decl.name(),
        )
    }

    pub fn labelled_text(&self, ty: &Ty) -> String {
        ty.render_with(&Labelled(self))
    }

    /// `ty` as source in the viewer's package writes it, or `None` when it
    /// names a declaration that this package cannot.
    pub fn source_text(&self, ty: &Ty) -> Option<String> {
        let strategy = SourceSpelling {
            viewpoint: self,
            spellable: Cell::new(true),
        };
        let text = ty.render_with(&strategy);
        strategy.spellable.get().then_some(text)
    }

    pub fn package_prefix(&self, root: SourceRoot) -> Option<Cow<'_, str>> {
        if self.viewer == Some(root) {
            return None;
        }
        Some(match self.edge_name(root) {
            Some(edge) => Cow::Borrowed(edge.as_str()),
            None => self.display_package(root),
        })
    }

    /// The dotted path of a declaration for display: its
    /// [`source_path`](Self::source_path) where source can write one, else
    /// its [`labelled_path`](Self::labelled_path) — a diagnostic must still
    /// name it, and a canonical rendering spells every package.
    pub fn path(&self, decl: &DeclName) -> String {
        self.source_path(decl)
            .unwrap_or_else(|| self.labelled_path(decl))
    }
}

impl Viewpoint<'_> {
    fn builtin_class_keyword(&self, decl: &DeclName) -> Option<&'static str> {
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        let alias = baml_type::compiler_aliases::by_definition(lang, decl)?;
        matches!(
            alias.target,
            baml_type::compiler_aliases::AliasTarget::Media(_)
                | baml_type::compiler_aliases::AliasTarget::Set
        )
        .then(|| alias.display_name())
    }
}

fn join_path(package: &str, namespace: &[Name], name: &Name) -> String {
    std::iter::once(package)
        .chain(namespace.iter().map(Name::as_str))
        .chain(std::iter::once(name.as_str()))
        .collect::<Vec<_>>()
        .join(".")
}

/// The strategy behind [`Viewpoint::source_text`]: spells every head as
/// source would, recording whether source can spell them all.
struct SourceSpelling<'v, 'a> {
    viewpoint: &'v Viewpoint<'a>,
    spellable: Cell<bool>,
}

impl TyRenderStrategy<DeclName> for SourceSpelling<'_, '_> {
    fn qtn(&self, qtn: &DeclName) -> String {
        self.viewpoint.source_path(qtn).unwrap_or_else(|| {
            self.spellable.set(false);
            self.viewpoint.labelled_path(qtn)
        })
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
        // A synthetic effect parameter (`__effect_param_N`) is an
        // implementation detail of effect-polymorphic callbacks; show it as
        // `callback` in user-facing output.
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

impl Spell for SpelledTy {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        self.render_with(viewpoint)
    }
}

impl Spell for Interface {
    fn spell(&self, viewpoint: &Viewpoint<'_>) -> String {
        self.to_ty().render_with(viewpoint)
    }
}
