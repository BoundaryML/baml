//! `SemanticIndexBuilder` — walks `Vec<ast::Item>` and builds `FileSemanticIndex`.
//!
//! Allocates scopes in DFS pre-order with `TextRange`, builds the `ItemTree`,
//! collects `FileSymbolContributions`, and records expression→scope mappings
//! with per-scope `ScopeBindings`.
//!
//! Scope chain: Project → Package → Namespace* → File → Items.

mod bodies;
mod rust_decls;

use std::sync::Arc;

use baml_base::{AttributePosition, Name, SourceFile};
use baml_compiler_diagnostics::diagnostic::DiagnosticId;
use baml_compiler2_ast::{self as ast, LoweringDiagnostic};
use rustc_hash::FxHashMap;
use text_size::{TextRange, TextSize};

use crate::{
    contributions::{Contribution, Definition, DefinitionKind, FileSymbolContributions},
    diagnostic::{Hir2Diagnostic, MemberSite},
    file_package::file_package,
    ids::{ClassMarker, FunctionMarker, LocalItemId},
    item_tree::{ImplBlock, InterfaceFieldLink},
    loc::{ClassLoc, EnumLoc, FunctionLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::{FileScopeId, ItemScopeOwner, Scope, ScopeId, ScopeKind},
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

/// The head name used to seed an impl's stable `ImplId` from a target
/// `TypeExpr`: the last path segment (interface/class name), or a coarse shape
/// tag for non-path for-targets (primitives, list/map/union). This only needs
/// to be position-independent and reasonably collision-distributed — the
/// `LocalItemId` collision index disambiguates anything that shares a head.
fn impl_head_name(te: &ast::TypeExpr) -> Name {
    match &te.kind {
        ast::TypeExprKind::Path { path, .. } => {
            path.last().cloned().unwrap_or_else(|| Name::new("#path"))
        }
        _ => Name::new("#nonpath"),
    }
}

pub struct SemanticIndexBuilder<'db> {
    db: &'db dyn crate::Db,
    file: SourceFile,
    /// The namespace the file's items belong to, whose own items claim a
    /// written path's first segment before any package does.
    namespace_path: Vec<Name>,

    scopes: Vec<Scope>,
    scope_bindings: Vec<ScopeBindings>,
    /// Owning item -> its scope. Inverse of `Scope::owner`.
    item_scopes: FxHashMap<ItemScopeOwner, FileScopeId>,
    /// Stack of currently-open scope IDs.
    scope_stack: Vec<FileScopeId>,
    /// Depth of class scopes we're inside (> 0 means methods shouldn't
    /// contribute to top-level symbols — they belong to the class scope).
    class_depth: u32,
    /// The class most recently allocated: the owner of the in-body
    /// `implements` blocks that follow it in the item list.
    last_class: Option<LocalItemId<ClassMarker>>,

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

    item_tree: crate::item_tree::builder::ItemTreeBuilder,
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
            item_scopes: FxHashMap::default(),
            scope_stack: Vec::new(),
            class_depth: 0,
            last_class: None,
            expr_scopes: Vec::new(),
            lambda_scopes: Vec::new(),
            path_resolutions: Vec::new(),
            expr_metadata_scope_stack: Vec::new(),
            path_root_references: Vec::new(),
            lambda_stack: Vec::new(),
            item_tree: crate::item_tree::builder::ItemTreeBuilder::new(),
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
        for item in items {
            self.lower_item(item);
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

        // Drops the collision counter — it has no meaning once the tree is built.
        let (item_tree, item_tree_source_map) = self.item_tree.finish();

        FileSemanticIndex {
            scopes: self.scopes,
            expr_scopes: self.expr_scopes,
            lambda_scopes: self.lambda_scopes,
            scope_bindings: self.scope_bindings,
            scope_ids,
            item_scopes: self.item_scopes,
            item_tree: Arc::new(item_tree),
            item_tree_source_map: Arc::new(item_tree_source_map),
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

    /// Link a scope to the item it was opened for.
    ///
    /// Recorded here, at the one place that knows both, rather than recovered
    /// later by comparing `item.span == scope.range`.
    fn record_scope_owner(&mut self, scope: FileScopeId, owner: ItemScopeOwner) {
        self.scopes[scope.index() as usize].owner = Some(owner);
        self.item_scopes.insert(owner, scope);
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

    fn lower_item(&mut self, item: &ast::Item) {
        match item {
            ast::Item::Function(f) => {
                self.lower_function(f);
            }
            ast::Item::Class(c) => self.lower_class(c),
            ast::Item::Enum(e) => self.lower_enum(e),
            ast::Item::TypeAlias(ta) => self.lower_type_alias(ta),
            ast::Item::Let(l) => self.lower_let(l),
            ast::Item::Interface(i) => self.lower_interface(i),
            ast::Item::ImplementsFor(imp) => self.lower_implements_for(imp),
        }
    }

    fn lower_function(&mut self, f: &ast::FunctionDef) -> LocalItemId<FunctionMarker> {
        if let Some(ref crate_name) = f.rust_crate {
            self.validate_rust_crate_name(crate_name, f.rust_crate_span.unwrap_or(f.span));
        }
        let local_id = self.item_tree.alloc_function(f);
        let loc = FunctionLoc::new(self.db, self.file, local_id);
        self.reject_root_generics(&f.generic_params);

        // Only contribute as a top-level symbol if not inside a class.
        // Methods belong to the class scope, not the package namespace.
        if self.class_depth == 0 {
            self.reject_root_name(&f.name, f.name_span);
            self.value_contributions.push((
                f.name.clone(),
                Contribution {
                    name_span: f.name_span,
                    definition: Definition::Function(loc),
                },
            ));
        }

        self.push_scope(ScopeKind::Function, Some(f.name.clone()), f.span);
        let scope_id = self.current_scope_id();
        self.record_scope_owner(scope_id, ItemScopeOwner::Function(local_id));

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
        local_id
    }

    fn lower_class(&mut self, c: &ast::ClassDef) {
        if c.is_rust {
            if let Some(ref crate_name) = c.rust_crate {
                self.validate_rust_crate_name(crate_name, c.rust_crate_span.unwrap_or(c.span));
            }
            if let Some(first) = c.fields.first() {
                self.diagnostics.push(Hir2Diagnostic::RustClassHasFields {
                    class_name: c.name.clone(),
                    span: first.name_span,
                });
            }
            let root = file_package(self.db, self.file).root;
            let default_crate = (root.kind(self.db) == baml_base::SourceRootKind::Stdlib)
                .then(|| root.self_name(self.db))
                .flatten()
                .and_then(|name| baml_base::LangPackage::from_manifest_name(name.as_str()))
                .and_then(baml_base::LangPackage::default_rust_crate)
                .unwrap_or("default");
            let class_crate = c.rust_crate.as_deref().unwrap_or(default_crate);
            for method in &c.methods {
                let is_self_method = method
                    .params
                    .first()
                    .is_some_and(|p| p.name.as_str() == "self");
                if is_self_method
                    && let Some(ref method_crate) = method.rust_crate
                    && method_crate.as_str() != class_crate
                {
                    self.diagnostics
                        .push(Hir2Diagnostic::RustMethodCrateMismatch {
                            class_name: c.name.clone(),
                            method_name: method.name.clone(),
                            class_crate: Name::new(class_crate),
                            method_crate: method_crate.clone(),
                            span: method.rust_crate_span.unwrap_or(method.name_span),
                        });
                }
            }
        }
        let local_id = self.item_tree.alloc_class(c);
        self.last_class = Some(local_id);
        let loc = ClassLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&c.name, c.name_span);
        self.reject_root_generics(&c.generic_params);
        self.type_contributions.push((
            c.name.clone(),
            Contribution {
                name_span: c.name_span,
                definition: Definition::Class(loc),
            },
        ));

        self.push_scope(ScopeKind::Class, Some(c.name.clone()), c.span);
        let class_scope = self.current_scope_id();
        self.record_scope_owner(class_scope, ItemScopeOwner::Class(local_id));
        self.walk_tag_exprs(
            &c.attributes,
            c.fields.iter().map(|f| f.attributes.as_slice()),
            &c.tag_exprs,
        );

        // Unified per-scope duplicate detection: all members (fields, methods)
        // share one namespace so cross-kind collisions are also caught.
        self.emit_duplicate_diagnostics(
            c.fields
                .iter()
                .map(|f| (&f.name, f.name_span, DefinitionKind::Field))
                .chain(
                    c.methods
                        .iter()
                        .map(|m| (&m.name, m.name_span, DefinitionKind::Method)),
                ),
        );

        // Walk class methods — inside class scope, so methods won't be
        // contributed as top-level symbols. `Class::methods` carries ONLY the
        // class-level methods: an in-body `implements I { … }` block is its
        // own item (the AST gives it the class as its for-target), so its
        // methods live on the `ImplBlock` and resolve through the impl tier.
        self.class_depth += 1;
        let method_ids: Vec<_> = c.methods.iter().map(|m| self.lower_function(m)).collect();
        self.class_depth -= 1;

        self.item_tree.set_class_methods(local_id, method_ids);
        self.pop_scope();
    }

    /// Lower an `implements` block, in either spelling: the AST has already
    /// given an in-body block the class's generics and the class as its
    /// for-target, so one path serves both.
    fn lower_implements_for(&mut self, imp: &ast::ImplementsForDef) {
        self.class_depth += 1;
        self.reject_root_generics(&imp.generic_params);
        // A class-like scope named after the for-target's root, so TIR can
        // resolve `self` and the block's type variables in method bodies.
        let scope_name = match &imp.for_target.kind {
            baml_compiler2_ast::TypeExprKind::Path { path, .. } => path.first().cloned(),
            _ => None,
        };
        self.push_scope(ScopeKind::Class, scope_name, imp.span);
        let impl_scope = self.current_scope_id();
        let mut method_ids = Vec::new();
        for method in &imp.methods {
            let fid = self.lower_function(method);
            // BEP-044: remember which interface this method came from so
            // `default.<name>()` calls inside the body can resolve back to
            // the interface's default function.
            self.item_tree.record_method_interface_target(
                fid,
                imp.interface_target.clone(),
                imp.associated_type_bindings.clone(),
            );
            method_ids.push(fid);
        }
        self.pop_scope();
        self.class_depth -= 1;
        let iface_head = impl_head_name(&imp.interface_target);
        let for_head = impl_head_name(&imp.for_target);
        let owner = match imp.origin {
            baml_compiler2_ast::ImplOrigin::InBody => self.last_class,
            baml_compiler2_ast::ImplOrigin::OutOfBody => None,
        };
        let block = ImplBlock {
            for_target: imp.for_target.clone(),
            generics: imp.generic_params.clone(),
            origin: imp.origin,
            is_default: imp.is_default,
            owner,
            interface_target: imp.interface_target.clone(),
            field_links: imp
                .field_links
                .iter()
                .map(InterfaceFieldLink::from_ast)
                .collect(),
            associated_type_bindings: imp.associated_type_bindings.clone(),
            methods: method_ids,
            span: imp.span,
            docstring: imp.docstring.clone(),
        };
        let impl_id = self.item_tree.alloc_impl(&iface_head, &for_head, block);
        self.record_scope_owner(impl_scope, ItemScopeOwner::Impl(impl_id));
    }

    /// Lower an `interface I { ... }` declaration (BEP-044).
    ///
    /// Mirrors `lower_class`: contributes the interface name to the type
    /// namespace, pushes a member scope, walks default-method bodies so their
    /// expressions get HIR scope coverage, and stores everything in the item
    /// tree via `alloc_interface`.
    fn lower_interface(&mut self, i: &ast::InterfaceDef) {
        // Contribute the interface's name to the type namespace first so
        // that within its own scope (and inside the bodies of its default
        // methods) `Self`-style references resolve back to this interface.
        // The interface's `local_id` is allocated only after the default
        // methods so we can record their `FunctionMarker` ids on the
        // interface.
        self.push_scope(ScopeKind::Class, Some(i.name.clone()), i.span);
        let interface_scope = self.current_scope_id();

        // BEP-044: default methods are lowered inside the interface's
        // `Class`-kind scope so the semantic index reports the interface
        // as their enclosing type. Without that, MIR can't resolve `self`
        // back to the interface and field/method dispatch inside a default
        // body falls through to dynamic map lookup.
        self.class_depth += 1;
        let mut method_ids: Vec<_> = i
            .default_methods
            .iter()
            .map(|m| self.lower_function(m))
            .collect();
        self.class_depth -= 1;
        // Required signatures are the SAME item kind, just bodyless
        // (r-a's shape); no body walk, so no scope coverage needed — but
        // the names a signature declares are checked like a body's.
        method_ids.extend(i.required_methods.iter().map(|m| {
            self.reject_root_generics(&m.generic_params);
            for param in &m.params {
                self.reject_root_name(&param.name, param.name_span);
            }
            self.item_tree.alloc_function_signature(m)
        }));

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

        let local_id = self.item_tree.alloc_interface(i, method_ids);
        self.record_scope_owner(interface_scope, ItemScopeOwner::Interface(local_id));
        let loc = InterfaceLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&i.name, i.name_span);
        self.reject_root_generics(&i.generic_params);
        self.type_contributions.push((
            i.name.clone(),
            Contribution {
                name_span: i.name_span,
                definition: Definition::Interface(loc),
            },
        ));

        // Member duplicate detection — interface fields and method names share
        // a single namespace (just like classes).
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
        let defaults = i
            .default_methods
            .iter()
            .map(|m| (&m.name, m.name_span, DefinitionKind::Method));
        self.emit_duplicate_diagnostics(
            fields
                .chain(associated_types)
                .chain(required)
                .chain(defaults),
        );

        self.pop_scope();
    }

    fn lower_enum(&mut self, e: &ast::EnumDef) {
        let local_id = self.item_tree.alloc_enum(e);
        let loc = EnumLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&e.name, e.name_span);
        self.type_contributions.push((
            e.name.clone(),
            Contribution {
                name_span: e.name_span,
                definition: Definition::Enum(loc),
            },
        ));

        self.push_scope(ScopeKind::Enum, Some(e.name.clone()), e.span);
        let scope = self.current_scope_id();
        self.record_scope_owner(scope, ItemScopeOwner::Enum(local_id));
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

    fn lower_type_alias(&mut self, ta: &ast::TypeAliasDef) {
        let local_id = self.item_tree.alloc_type_alias(ta);
        let loc = TypeAliasLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&ta.name, ta.name_span);
        self.type_contributions.push((
            ta.name.clone(),
            Contribution {
                name_span: ta.name_span,
                definition: Definition::TypeAlias(loc),
            },
        ));

        self.push_scope(ScopeKind::TypeAlias, Some(ta.name.clone()), ta.span);
        let scope = self.current_scope_id();
        self.record_scope_owner(scope, ItemScopeOwner::TypeAlias(local_id));
        self.pop_scope();
    }

    fn lower_let(&mut self, l: &ast::LetDef) {
        let local_id = self.item_tree.alloc_let(l);
        let loc = LetLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&l.name, l.name_span);
        self.value_contributions.push((
            l.name.clone(),
            Contribution {
                name_span: l.name_span,
                definition: Definition::Let(loc),
            },
        ));

        self.push_scope(ScopeKind::Let, Some(l.name.clone()), l.span);
        let scope = self.current_scope_id();
        self.record_scope_owner(scope, ItemScopeOwner::Let(local_id));
        if let Some((ref body, ref source_map)) = l.initializer {
            self.walk_expr_body(body, source_map);
        }
        self.pop_scope();
    }
}
