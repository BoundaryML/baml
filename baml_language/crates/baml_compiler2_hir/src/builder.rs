//! `SemanticIndexBuilder` — walks `Vec<ast::Item>` and builds `FileSemanticIndex`.
//!
//! Allocates scopes in DFS pre-order with `TextRange`, builds the `ItemTree`,
//! collects `FileSymbolContributions`, and records expression→scope mappings
//! with per-scope `ScopeBindings`.
//!
//! Scope chain: Project → Package → Namespace* → File → Items.

mod bodies;
mod rust_decls;

use std::hash::Hash;

use baml_base::{AttributePosition, Name, SourceFile};
use baml_compiler_diagnostics::diagnostic::DiagnosticId;
use baml_compiler2_ast as ast;
use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap};
use text_size::{TextRange, TextSize};

use crate::{
    contributions::{Contribution, Definition, DefinitionKind},
    diagnostic::{Hir2Diagnostic, MemberSite},
    file_package::file_package,
    ids::LocalItemId,
    item_data::ScopeOwner,
    item_tree::{ItemEntry, ItemSource, impl_head_name, required_method},
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::{FileScopeId, Scope, ScopeId, ScopeKind},
    semantic_index::{
        BindingId, DefinitionSite, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        LocalBinding, PathResolution, ScopeBindings,
    },
};

pub(crate) struct SemanticIndexBuilder<'db> {
    db: &'db dyn crate::Db,
    file: SourceFile,
    /// The namespace the file's items belong to, whose own items claim a
    /// written path's first segment before any package does.
    namespace_path: Vec<Name>,
    /// Stack of currently-open scope IDs.
    scope_stack: Vec<FileScopeId>,
    /// The class most recently lowered: the owner of the in-body
    /// `implements` blocks that follow it in the item list.
    last_class: Option<ClassLoc<'db>>,
    /// How many items have taken each hash, under the first one's `Loc`: the
    /// collision number of the next (see [`LocalItemId::new`]).
    same_hash: FxHashMap<ScopeOwner<'db>, u16>,
    index: FileSemanticIndex<'db>,
}

impl<'db> SemanticIndexBuilder<'db> {
    pub(crate) fn new(db: &'db dyn crate::Db, file: SourceFile) -> Self {
        Self {
            db,
            file,
            namespace_path: file_package(db, file).namespace_path,
            scope_stack: Vec::new(),
            last_class: None,
            same_hash: FxHashMap::default(),
            index: FileSemanticIndex::default(),
        }
    }

    /// Build the `FileSemanticIndex` from a list of AST items.
    ///
    /// `file_range` is the full text range of the file (used for
    /// Project/Package/Namespace/File scopes).
    pub(crate) fn build(
        mut self,
        items: &[ast::Item],
        file_range: TextRange,
    ) -> FileSemanticIndex<'db> {
        // The structural scopes: Project → Package → Namespace* → File. The
        // package's name, if it declares one, is only there for dumps.
        self.push_scope(ScopeKind::Project, None, file_range);
        let package_name = self.file.source_root(self.db).self_name(self.db);
        self.push_scope(ScopeKind::Package, package_name, file_range);
        for name in self.namespace_path.clone() {
            self.push_scope(ScopeKind::Namespace, Some(name), file_range);
        }
        let file_name = Name::new(self.file.path(self.db).file_name());
        self.push_scope(ScopeKind::File, Some(file_name), file_range);

        for (index, item) in items.iter().enumerate() {
            self.lower_item(item, index);
        }
        self.validate_phase1_builtin_contracts(items);

        while !self.scope_stack.is_empty() {
            self.pop_scope();
        }

        // The tables are searched by key.
        self.index.expr_scopes.sort_by_key(|(key, _)| *key);
        self.index.lambda_scopes.sort_by_key(|(key, _)| *key);
        self.index.path_resolutions.sort_by_key(|(key, _)| *key);
        self.index
    }

    // ── Scope management ────────────────────────────────────────────────────

    fn push_scope(&mut self, kind: ScopeKind, name: Option<Name>, range: TextRange) {
        #[allow(clippy::cast_possible_truncation)]
        let id = FileScopeId::new(self.index.scopes.len() as u32);
        let parent = self.scope_stack.last().copied();
        self.index.scopes.push(Scope {
            parent,
            kind,
            name,
            owner: None,
            range,
            descendants: id.next()..id.next(), // empty initially; filled on pop
            is_template_body: false,
        });
        self.index.scope_bindings.push(ScopeBindings::default());
        self.index
            .scope_ids
            .push(ScopeId::new(self.db, self.file, id));
        self.scope_stack.push(id);
    }

    /// Open the scope of `item`, linking the two.
    fn push_item_scope(
        &mut self,
        item: impl Into<ScopeOwner<'db>>,
        kind: ScopeKind,
        name: Option<Name>,
        range: TextRange,
    ) {
        let item = item.into();
        self.push_scope(kind, name, range);
        let scope = self.current_scope_id();
        self.index.scopes[scope.index() as usize].owner = Some(item);
        self.index.item_tree[&item].scope = Some(scope);
    }

    fn pop_scope(&mut self) {
        let popped = self.scope_stack.pop().expect("scope stack underflow");
        #[allow(clippy::cast_possible_truncation)]
        let children_end = FileScopeId::new(self.index.scopes.len() as u32);
        self.index.scopes[popped.index() as usize].descendants.end = children_end;
    }

    fn current_scope_id(&self) -> FileScopeId {
        *self.scope_stack.last().expect("no current scope")
    }

    /// The dotted path of the open items, e.g. `Foo.bar`.
    fn current_scope_path(&self) -> Option<Name> {
        let open = self.scope_stack.iter();
        let items = open
            .map(|id| &self.index.scopes[id.index() as usize])
            .filter(|scope| scope.owner.is_some());
        let parts: Vec<&str> = items
            .filter_map(|scope| scope.name.as_ref().map(Name::as_str))
            .collect();
        (!parts.is_empty()).then(|| Name::new(parts.join(".")))
    }

    fn report(
        &mut self,
        id: DiagnosticId,
        message: impl Into<String>,
        span: TextRange,
        label: impl Into<String>,
    ) {
        self.index
            .diagnostics
            .push(Hir2Diagnostic::DiagnosticMessage {
                diagnostic_id: id,
                message: message.into(),
                span,
                label: label.into(),
            });
    }

    /// Emit a `DuplicateDefinition` diagnostic for any parameter name that
    /// appears more than once in a function or lambda signature. Applies
    /// uniformly to positional and defaulted parameters — both share the
    /// same `params` vector, and any name collision among them would make
    /// later references to the name ambiguous within the body.
    fn emit_duplicate_param_diagnostics(&mut self, params: &[ast::Param]) {
        self.emit_duplicate_diagnostics(
            params
                .iter()
                .map(|p| (&p.name, p.name_span, DefinitionKind::Parameter)),
        );
    }

    /// `root` is the path to the package itself
    /// ([`crate::package::ROOT_SEGMENT`]) and names nothing else: not a
    /// binding, an item, or a type parameter — so `root.X` always means this
    /// package's `X`.
    fn reject_root_name(&mut self, name: &Name, span: TextRange) {
        if name.as_str() == crate::package::ROOT_SEGMENT {
            self.report(
                DiagnosticId::RootIsReserved,
                "`root` is the path to this package and cannot name a binding, an item, or a \
                 type parameter",
                span,
                "`root` is this package",
            );
        }
    }

    /// [`Self::reject_root_name`] over an item's type parameters.
    fn reject_root_generics(&mut self, generics: &[ast::GenericParam]) {
        for generic in generics {
            self.reject_root_name(&generic.name, generic.name_span);
        }
    }

    /// Emit `DuplicateDefinition` diagnostics for any name declared at more
    /// than one of `sites` (name, name span, kind), the first one first.
    fn emit_duplicate_diagnostics<'a>(
        &mut self,
        sites: impl IntoIterator<Item = (&'a Name, TextRange, DefinitionKind)>,
    ) {
        let scope = self.current_scope_path();
        let sites = sites
            .into_iter()
            .map(|(name, range, kind)| (name, MemberSite { range, kind }));
        for (name, sites) in repeated_names(sites) {
            self.index
                .diagnostics
                .push(Hir2Diagnostic::DuplicateDefinition {
                    name,
                    scope: scope.clone(),
                    sites,
                });
        }
    }

    // ── Item lowering ────────────────────────────────────────────────────────

    /// Record an item under the `Loc` that `new` makes of its id.
    fn alloc<L: Copy + Into<ScopeOwner<'db>>>(
        &mut self,
        key: impl Hash,
        new: impl Fn(&'db dyn crate::Db, SourceFile, LocalItemId) -> L,
        source: ItemSource,
        owner: Option<ScopeOwner<'db>>,
    ) -> L {
        let loc = |collision| new(self.db, self.file, LocalItemId::new(&key, collision));
        let first = loc(0);
        let taken = self.same_hash.entry(first.into()).or_default();
        let loc = if *taken == 0 { first } else { loc(*taken) };
        *taken = taken
            .checked_add(1)
            .expect("fewer than 65536 items share a hash");
        let entry = ItemEntry {
            source,
            owner,
            methods: Vec::new(),
            scope: None,
        };
        self.index.item_tree.insert(loc.into(), entry);
        loc
    }

    /// Contribute a top-level item's name to the package namespace.
    fn contribute(&mut self, name: &Name, name_span: TextRange, definition: Definition<'db>) {
        self.reject_root_name(name, name_span);
        let contributions = &mut self.index.symbol_contributions;
        let namespace = match definition {
            Definition::Function(_) | Definition::Let(_) => &mut contributions.values,
            _ => &mut contributions.types,
        };
        namespace.push((
            name.clone(),
            Contribution {
                name_span,
                definition,
            },
        ));
    }

    /// `index` is the item's place in the file's AST.
    fn lower_item(&mut self, item: &ast::Item, index: usize) {
        match item {
            ast::Item::Function(f) => {
                self.lower_function(f, ItemSource::Item(index), None);
            }
            ast::Item::Class(c) => self.lower_class(c, index),
            ast::Item::Enum(e) => self.lower_enum(e, index),
            ast::Item::TypeAlias(ta) => self.lower_type_alias(ta, index),
            ast::Item::Let(l) => self.lower_let(l, index),
            ast::Item::Interface(i) => self.lower_interface(i, index),
            ast::Item::ImplementsFor(imp) => self.lower_implements_for(imp, index),
        }
    }

    /// Lower a function item, or a method of `owner`, which belongs to its
    /// owner's scope and not to the package namespace.
    fn lower_function(
        &mut self,
        f: &ast::FunctionDef,
        source: ItemSource,
        owner: Option<ScopeOwner<'db>>,
    ) -> FunctionLoc<'db> {
        if let Some(ref crate_name) = f.rust_crate {
            self.validate_rust_crate_name(crate_name, f.rust_crate_span.unwrap_or(f.span));
        }
        let loc = self.alloc(&f.name, FunctionLoc::new, source, owner);
        self.reject_root_generics(&f.generic_params);
        if owner.is_none() {
            self.contribute(&f.name, f.name_span, Definition::Function(loc));
        }

        if let (Some(first), Some(last)) = (f.attributes.first(), f.attributes.last()) {
            self.push_scope(ScopeKind::Block, None, first.span.cover(last.span));
            let tags_scope = self.current_scope_id().index() as usize;
            self.index.scopes[tags_scope].owner = Some(ScopeOwner::FunctionTags(loc));
            self.walk_tag_exprs(&f.attributes, [], &f.tag_exprs);
            self.pop_scope();
        }

        self.push_item_scope(loc, ScopeKind::Function, Some(f.name.clone()), f.span);
        let scope_id = self.current_scope_id();
        for (idx, param) in f.params.iter().enumerate() {
            self.reject_root_name(&param.name, param.name_span);
            self.index.scope_bindings[scope_id.index() as usize]
                .params
                .push((param.name.clone(), idx));
        }
        self.emit_duplicate_param_diagnostics(&f.params);
        self.walk_parameter_defaults(&f.params, &f.defaults);

        if let Some(ast::FunctionBodyDef::Expr(ref body, ref source_map)) = f.body {
            self.walk_expr_body(body, source_map);
        }

        self.pop_scope();
        loc
    }

    /// Lower the methods with a body that `owner`, the AST item at `index`,
    /// declares.
    fn lower_methods(
        &mut self,
        owner: impl Into<ScopeOwner<'db>>,
        index: usize,
        methods: &[ast::FunctionDef],
    ) {
        let owner = owner.into();
        for (method, f) in methods.iter().enumerate() {
            let loc = self.lower_function(f, ItemSource::Method(index, method), Some(owner));
            self.index.item_tree[&owner].methods.push(loc);
        }
    }

    fn lower_class(&mut self, c: &ast::ClassDef, index: usize) {
        self.validate_rust_class(c);
        let loc = self.alloc(&c.name, ClassLoc::new, ItemSource::Item(index), None);
        self.last_class = Some(loc);
        self.contribute(&c.name, c.name_span, Definition::Class(loc));
        self.reject_root_generics(&c.generic_params);

        self.push_item_scope(loc, ScopeKind::Class, Some(c.name.clone()), c.span);
        self.walk_tag_exprs(
            &c.attributes,
            c.fields.iter().map(|f| f.attributes.as_slice()),
            &c.tag_exprs,
        );

        // Fields and methods share one namespace, so cross-kind collisions are
        // also caught.
        let fields = c
            .fields
            .iter()
            .map(|f| (&f.name, f.name_span, DefinitionKind::Field));
        self.emit_duplicate_diagnostics(fields.chain(method_names(&c.methods)));

        self.lower_methods(loc, index, &c.methods);
        self.pop_scope();
    }

    /// Lower an `implements` block, in either spelling: the AST has already
    /// given an in-body block the class's generics and the class as its
    /// for-target, so one path serves both.
    fn lower_implements_for(&mut self, imp: &ast::ImplementsForDef, index: usize) {
        self.reject_root_generics(&imp.generic_params);
        let owner = match imp.origin {
            ast::ImplOrigin::InBody => self.last_class.map(Into::into),
            ast::ImplOrigin::OutOfBody => None,
        };
        let heads = (
            impl_head_name(&imp.interface_target),
            impl_head_name(&imp.for_target),
        );
        let loc = self.alloc(heads, ImplLoc::new, ItemSource::Item(index), owner);
        // A class-like scope named after the for-target's root, so that `self`
        // and the block's type variables resolve in method bodies.
        let scope_name = match &imp.for_target.kind {
            ast::TypeExprKind::Path { path, .. } => path.first().cloned(),
            _ => None,
        };
        self.push_item_scope(loc, ScopeKind::Class, scope_name, imp.span);
        self.emit_duplicate_diagnostics(method_names(&imp.methods));
        self.lower_methods(loc, index, &imp.methods);
        self.pop_scope();
    }

    fn lower_interface(&mut self, i: &ast::InterfaceDef, index: usize) {
        let loc = self.alloc(&i.name, InterfaceLoc::new, ItemSource::Item(index), None);
        self.push_item_scope(loc, ScopeKind::Class, Some(i.name.clone()), i.span);
        self.lower_methods(loc, index, &i.default_methods);
        // A required signature is the same kind of item, just bodyless. With no
        // body to walk it opens no scope, but the names it declares are checked
        // like a body's.
        for m in &i.required_methods {
            self.reject_root_generics(&m.generic_params);
            for param in &m.params {
                self.reject_root_name(&param.name, param.name_span);
            }
            let source = ItemSource::Required(Box::new(required_method(m)));
            let method = self.alloc(&m.name, FunctionLoc::new, source, Some(loc.into()));
            self.index.item_tree[&ScopeOwner::Interface(loc)]
                .methods
                .push(method);
        }

        // An interface is a contract, not a data type: neither it nor its
        // fields take attributes.
        self.reject_tags(&i.attributes, AttributePosition::Interface);
        for field in &i.fields {
            self.reject_tags(&field.attributes, AttributePosition::InterfaceField);
        }

        self.contribute(&i.name, i.name_span, Definition::Interface(loc));
        self.reject_root_generics(&i.generic_params);

        // All members share one namespace, as in a class.
        let fields = i
            .fields
            .iter()
            .map(|f| (&f.name, f.name_span, DefinitionKind::Field));
        let associated_types = i
            .associated_types
            .iter()
            .map(|a| (&a.name, a.name_span, DefinitionKind::AssociatedType));
        let required = i
            .required_methods
            .iter()
            .map(|m| (&m.name, m.name_span, DefinitionKind::Method));
        self.emit_duplicate_diagnostics(
            fields
                .chain(associated_types)
                .chain(required)
                .chain(method_names(&i.default_methods)),
        );

        self.pop_scope();
    }

    /// Report every tag on a declaration that takes none.
    fn reject_tags(&mut self, tags: &[ast::TagAttr], position: AttributePosition) {
        let rejected = tags.iter().map(|tag| Hir2Diagnostic::UnknownAttribute {
            attr_name: Name::new(tag.dotted_name()),
            position,
            span: tag.span,
        });
        self.index.diagnostics.extend(rejected);
    }

    fn lower_enum(&mut self, e: &ast::EnumDef, index: usize) {
        let loc = self.alloc(&e.name, EnumLoc::new, ItemSource::Item(index), None);
        self.contribute(&e.name, e.name_span, Definition::Enum(loc));

        self.push_item_scope(loc, ScopeKind::Enum, Some(e.name.clone()), e.span);
        self.walk_tag_exprs(
            &e.attributes,
            e.variants.iter().map(|v| v.attributes.as_slice()),
            &e.tag_exprs,
        );
        self.emit_duplicate_diagnostics(
            e.variants
                .iter()
                .map(|v| (&v.name, v.name_span, DefinitionKind::Variant)),
        );
        self.pop_scope();
    }

    fn lower_type_alias(&mut self, ta: &ast::TypeAliasDef, index: usize) {
        let loc = self.alloc(&ta.name, TypeAliasLoc::new, ItemSource::Item(index), None);
        self.contribute(&ta.name, ta.name_span, Definition::TypeAlias(loc));
        self.reject_root_generics(&ta.generic_params);
        self.push_item_scope(loc, ScopeKind::TypeAlias, Some(ta.name.clone()), ta.span);
        self.pop_scope();
    }

    fn lower_let(&mut self, l: &ast::LetDef, index: usize) {
        let loc = self.alloc(&l.name, LetLoc::new, ItemSource::Item(index), None);
        self.contribute(&l.name, l.name_span, Definition::Let(loc));
        self.push_item_scope(loc, ScopeKind::Let, Some(l.name.clone()), l.span);
        if let Some((ref body, ref source_map)) = l.initializer {
            self.walk_expr_body(body, source_map);
        }
        self.pop_scope();
    }
}

fn method_names(
    methods: &[ast::FunctionDef],
) -> impl Iterator<Item = (&Name, TextRange, DefinitionKind)> {
    methods
        .iter()
        .map(|m| (&m.name, m.name_span, DefinitionKind::Method))
}

/// The names that occur more than once, each with all its sites.
fn repeated_names<'a, S>(
    sites: impl Iterator<Item = (&'a Name, S)>,
) -> impl Iterator<Item = (Name, Vec<S>)> {
    let mut by_name: IndexMap<&Name, Vec<S>, FxBuildHasher> = IndexMap::default();
    for (name, site) in sites {
        by_name.entry(name).or_default().push(site);
    }
    by_name
        .into_iter()
        .filter(|(_, sites)| sites.len() > 1)
        .map(|(name, sites)| (name.clone(), sites))
}
