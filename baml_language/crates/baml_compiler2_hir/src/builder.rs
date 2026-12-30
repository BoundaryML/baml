//! `SemanticIndexBuilder` — walks `Vec<ast::Item>` and builds `FileSemanticIndex`.
//!
//! Allocates scopes in DFS pre-order with `TextRange`, builds the `ItemTree`,
//! collects `FileSymbolContributions`, and records expression→scope mappings
//! with per-scope `ScopeBindings`.
//!
//! Scope chain: Project → Package → Namespace* → File → Items.

mod bodies;
mod rust_decls;

use std::{hash::Hash, sync::Arc};

use baml_base::{AttributePosition, Name, SourceFile};
use baml_compiler_diagnostics::diagnostic::DiagnosticId;
use baml_compiler2_ast::{self as ast, LoweringDiagnostic};
use rustc_hash::FxHashMap;
use text_size::{TextRange, TextSize};

use crate::{
    contributions::{Contribution, Definition, DefinitionKind, FileSymbolContributions},
    diagnostic::{Hir2Diagnostic, MemberSite},
    file_package::file_package,
    ids::LocalItemId,
    item_data::ScopeOwner,
    item_tree::{ItemEntry, ItemSource, ItemTree, impl_head_name, required_method},
    loc::{ClassLoc, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::{FileScopeId, Scope, ScopeId, ScopeKind},
    semantic_index::{
        BindingId, DefinitionSite, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        LocalBinding, PathResolution, ScopeBindings, SemanticIndexExtra,
        visible_binding_at_in_scopes,
    },
};

#[derive(Debug, Clone)]
struct PathRootReference {
    name: Name,
    use_scope: FileScopeId,
    use_offset: TextSize,
    owner_lambda: Option<FileScopeId>,
}

/// Per introduced name: its source range and the `Pattern::Bind` node that
/// introduces it.
type PatternNames = FxHashMap<Name, (TextRange, ast::PatId)>;

pub struct SemanticIndexBuilder<'db> {
    db: &'db dyn crate::Db,
    file: SourceFile,
    /// The namespace the file's items belong to, whose own items claim a
    /// written path's first segment before any package does.
    namespace_path: Vec<Name>,

    scopes: Vec<Scope<'db>>,
    scope_bindings: Vec<ScopeBindings>,
    /// Stack of currently-open scope IDs.
    scope_stack: Vec<FileScopeId>,
    /// The class most recently lowered: the owner of the in-body
    /// `implements` blocks that follow it in the item list.
    last_class: Option<ClassLoc<'db>>,

    /// Expression to lexical scope mappings, sorted by arena-safe key at the end.
    expr_scopes: Vec<(ExprMetadataKey, FileScopeId)>,
    /// Lambda expression -> the `Lambda` scope it opened (span-free join).
    lambda_scopes: Vec<(ExprMetadataKey, FileScopeId)>,

    /// Path root resolutions, sorted by arena-safe expression key at the end.
    path_resolutions: Vec<(ExprMetadataKey, PathResolution)>,
    /// Arena namespace active while walking an expression body or defaults.
    expr_metadata_scope_stack: Vec<ExprMetadataScope>,
    /// Path-root references collected while walking source order. Unlike
    /// `expr_scopes`, this carries the scope and innermost lambda context at
    /// collection time so capture analysis does not rely on arena-local `ExprId`s.
    path_root_references: Vec<PathRootReference>,
    lambda_stack: Vec<FileScopeId>,

    item_tree: ItemTree<'db>,
    type_contributions: Vec<(Name, Contribution<'db>)>,
    value_contributions: Vec<(Name, Contribution<'db>)>,
    diagnostics: Vec<Hir2Diagnostic>,
    lowering_diagnostics: Vec<LoweringDiagnostic>,
}

impl<'db> SemanticIndexBuilder<'db> {
    pub fn new(db: &'db dyn crate::Db, file: SourceFile) -> Self {
        Self {
            db,
            file,
            namespace_path: Vec::new(),
            scopes: Vec::new(),
            scope_bindings: Vec::new(),
            scope_stack: Vec::new(),
            last_class: None,
            expr_scopes: Vec::new(),
            lambda_scopes: Vec::new(),
            path_resolutions: Vec::new(),
            expr_metadata_scope_stack: Vec::new(),
            path_root_references: Vec::new(),
            lambda_stack: Vec::new(),
            item_tree: ItemTree::default(),
            type_contributions: Vec::new(),
            value_contributions: Vec::new(),
            diagnostics: Vec::new(),
            lowering_diagnostics: Vec::new(),
        }
    }

    /// Set lowering diagnostics produced during CST → AST lowering.
    #[must_use]
    pub fn with_lowering_diagnostics(mut self, diags: Vec<LoweringDiagnostic>) -> Self {
        self.lowering_diagnostics = diags;
        self
    }

    /// Build the `FileSemanticIndex` from a list of AST items.
    ///
    /// `file_range` is the full text range of the file (used for
    /// Project/Package/Namespace/File scopes).
    pub fn build(mut self, items: &[ast::Item], file_range: TextRange) -> FileSemanticIndex<'db> {
        let pkg_info = file_package(self.db, self.file);
        self.namespace_path.clone_from(&pkg_info.namespace_path);

        // Build scope chain: Project → Package → Namespace* → File
        self.push_scope(ScopeKind::Project, None, file_range);
        // A structural scope: its name is never consulted for resolution; it
        // carries the package's own name, when it declares one, for dumps.
        self.push_scope(
            ScopeKind::Package,
            pkg_info.root.self_name(self.db),
            file_range,
        );
        for ns in &pkg_info.namespace_path {
            self.push_scope(ScopeKind::Namespace, Some(ns.clone()), file_range);
        }
        let file_name = Name::new(self.file.path(self.db).file_name());
        self.push_scope(ScopeKind::File, Some(file_name), file_range);

        // Walk AST items
        for (index, item) in items.iter().enumerate() {
            self.lower_item(item, index);
        }
        self.validate_phase1_builtin_contracts(items);

        // Pop: File, Namespace*, Package, Project
        self.pop_scope(); // File
        for _ in &pkg_info.namespace_path {
            self.pop_scope(); // Namespace*
        }
        self.pop_scope(); // Package
        self.pop_scope(); // Project

        // Sort expr_scopes for binary search
        self.expr_scopes.sort_by_key(|(key, _)| *key);
        self.lambda_scopes.sort_by_key(|(key, _)| *key);

        // Sort path_resolutions for binary search
        self.path_resolutions.sort_by_key(|(key, _)| *key);

        // Pre-intern ScopeIds for each FileScopeId
        let scope_ids: Vec<ScopeId<'db>> = (0..self.scopes.len())
            .map(|i| {
                #[allow(clippy::cast_possible_truncation)]
                ScopeId::new(self.db, self.file, FileScopeId::new(i as u32))
            })
            .collect();

        let extra = if self.diagnostics.is_empty() && self.lowering_diagnostics.is_empty() {
            None
        } else {
            Some(Box::new(SemanticIndexExtra {
                diagnostics: self.diagnostics,
                lowering_diagnostics: self.lowering_diagnostics,
            }))
        };

        FileSemanticIndex {
            scopes: self.scopes,
            expr_scopes: self.expr_scopes,
            lambda_scopes: self.lambda_scopes,
            scope_bindings: self.scope_bindings,
            scope_ids,
            item_tree: self.item_tree,
            symbol_contributions: Arc::new(FileSymbolContributions {
                types: self.type_contributions,
                values: self.value_contributions,
            }),
            extra,
            path_resolutions: self.path_resolutions,
        }
    }

    // ── Scope management ────────────────────────────────────────────────────

    fn push_scope(&mut self, kind: ScopeKind, name: Option<Name>, range: TextRange) {
        #[allow(clippy::cast_possible_truncation)]
        let id = FileScopeId::new(self.scopes.len() as u32);
        let parent = self.scope_stack.last().copied();
        self.scopes.push(Scope {
            parent,
            kind,
            name,
            owner: None,
            range,
            descendants: id.next()..id.next(), // empty initially; filled on pop
            is_template_body: false,
        });
        self.scope_bindings.push(ScopeBindings::new());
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
        self.scopes[scope.index() as usize].owner = Some(item);
        self.item_tree[&item].scope = Some(scope);
    }

    fn pop_scope(&mut self) {
        let popped = self.scope_stack.pop().expect("scope stack underflow");
        #[allow(clippy::cast_possible_truncation)]
        let children_end = FileScopeId::new(self.scopes.len() as u32);
        self.scopes[popped.index() as usize].descendants.end = children_end;
    }

    fn current_scope_id(&self) -> FileScopeId {
        *self.scope_stack.last().expect("no current scope")
    }

    // ── Expression recording ─────────────────────────────────────────────────

    /// Record that an expression belongs to the current scope.
    fn current_expr_metadata_key(&self, expr_id: ast::ExprId) -> ExprMetadataKey {
        let scope = *self
            .expr_metadata_scope_stack
            .last()
            .expect("expression walked without an arena namespace");
        ExprMetadataKey::new(scope, expr_id)
    }

    fn record_expr_scope(&mut self, expr_id: ast::ExprId) {
        let key = self.current_expr_metadata_key(expr_id);
        self.expr_scopes.push((key, self.current_scope_id()));
    }

    /// Build a dotted scope path from the current scope stack, e.g. `Foo.Bar`.
    /// Skips structural scopes (Project, Package, Namespace, File).
    fn current_scope_path(&self) -> Option<Name> {
        let parts: Vec<&str> = self
            .scope_stack
            .iter()
            .filter_map(|id| {
                let scope = &self.scopes[id.index() as usize];
                match scope.kind {
                    ScopeKind::Project
                    | ScopeKind::Package
                    | ScopeKind::Namespace
                    | ScopeKind::File => None,
                    _ => scope.name.as_ref().map(Name::as_str),
                }
            })
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(Name::new(parts.join(".")))
        }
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
            self.diagnostics
                .push(Hir2Diagnostic::RootIsReserved { span });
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
        let mut seen: FxHashMap<Name, Vec<MemberSite>> = FxHashMap::default();
        for (name, range, kind) in sites {
            seen.entry(name.clone())
                .or_default()
                .push(MemberSite { range, kind });
        }
        let scope = self.current_scope_path();
        for (name, sites) in seen {
            if sites.len() > 1 {
                self.diagnostics.push(Hir2Diagnostic::DuplicateDefinition {
                    name,
                    scope: scope.clone(),
                    sites,
                });
            }
        }
    }

    // ── Item lowering ────────────────────────────────────────────────────────

    /// Record an item under the `Loc` that `new` makes of its id: the first
    /// one of its `key` (see [`LocalItemId::new`]) no earlier item took.
    fn alloc<L: Copy + Into<ScopeOwner<'db>>>(
        &mut self,
        key: impl Hash,
        new: impl Fn(&'db dyn crate::Db, SourceFile, LocalItemId) -> L,
        source: ItemSource,
        owner: Option<ScopeOwner<'db>>,
    ) -> L {
        let loc = (0..=u16::MAX)
            .map(|collision| new(self.db, self.file, LocalItemId::new(&key, collision)))
            .find(|&loc| !self.item_tree.contains_key(&loc.into()))
            .expect("fewer than 65536 items share a hash");
        let entry = ItemEntry {
            source,
            owner,
            methods: Vec::new(),
            scope: None,
        };
        self.item_tree.insert(loc.into(), entry);
        loc
    }

    /// Contribute a top-level item's name to the package namespace.
    fn contribute(&mut self, name: &Name, name_span: TextRange, definition: Definition<'db>) {
        self.reject_root_name(name, name_span);
        let namespace = match definition {
            Definition::Function(_) | Definition::Let(_) => &mut self.value_contributions,
            _ => &mut self.type_contributions,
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

        self.push_item_scope(loc, ScopeKind::Function, Some(f.name.clone()), f.span);
        let scope_id = self.current_scope_id();
        for (idx, param) in f.params.iter().enumerate() {
            self.reject_root_name(&param.name, param.name_span);
            self.scope_bindings[scope_id.index() as usize]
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
            self.item_tree[&owner].methods.push(loc);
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
            self.item_tree[&ScopeOwner::Interface(loc)]
                .methods
                .push(method);
        }

        // An interface is a contract, not a data type: neither it nor its
        // fields take attributes.
        crate::attrs::reject_attributes(
            &i.attributes,
            AttributePosition::Interface,
            &mut self.diagnostics,
        );
        for field in &i.fields {
            crate::attrs::reject_attributes(
                &field.attributes,
                AttributePosition::InterfaceField,
                &mut self.diagnostics,
            );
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
